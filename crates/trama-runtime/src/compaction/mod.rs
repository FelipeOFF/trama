//! A compactação da thread no turno de provider (H18, H25, H27).
//!
//! Antes de cada request da rodada, o runtime estima o tamanho do que vai mandar. Na Anthropic e
//! na `OpenAI`, o request pede a compactação nativa no gatilho, e o provider compacta dentro dele;
//! o bloco que volta vira o marcador quando a rodada termina bem. Nos outros providers, e quando a
//! thread nem cabe na janela do modelo, como depois de trocar para um modelo menor, o runtime
//! compacta antes do request com um [`Method`], o resumo, e grava o marcador. Com o Jev nas
//! settings, ele compacta antes do request em qualquer provider, e o método da referência só vale
//! quando ele não compacta. Os requests seguintes partem do último marcador que o provider sabe
//! ler; o transcript guardado fica inteiro.
//!
//! Nos providers sem compactação nativa, o resumo continua a conversa da rodada quando o cache do
//! prompt está quente (J35). Em qualquer provider, a `compaction.avoid_long_context` compacta
//! antes do request que passaria do limiar de contexto longo do preço do modelo (J42); nos de
//! compactação nativa, pelo resumo, para que esse request não saia.

mod context;
mod hooks;
mod jev;
mod manual;
mod settings;
mod soft;
mod summary;
mod trigger;
mod view;

use std::future::Future;
use std::pin::Pin;

use trama_core::{
    CacheHistory, CacheRelationship, CacheRequest, Compaction, CompactionContent, CompactionMethod,
    ContentBlock, Message, MessageId, Purpose, Role, TokenUsage, Turn, TurnState,
};
use trama_db::Transcript;
use trama_llm::{CancellationToken, Model, Request};

use crate::model::TurnModel;
use crate::pricing;
use crate::provider_turn::added;
use crate::round::{RoundEnd, TurnContext};
use crate::session;
use crate::usage::{self, Requested};
use crate::{RuntimeError, TurnEvent};

pub use context::{ContextBreakdown, ContextUsage};
pub use jev::JEV_SETTING;
pub use manual::CompactNowRefusal;
pub use settings::automatic_default;
pub use settings::{AUTOMATIC_SETTING, CompactionSettings, METHOD_SETTING, SummaryRequest};
pub use summary::{Summary, fitted};
pub use view::View;

/// O beta da compactação nativa da Anthropic, que o catálogo põe nos modelos que a aceitam.
const ANTHROPIC_BETA: &str = "compact-2026-01-12";

/// O gatilho mais baixo da compactação nativa, que vale quando o request passa do limite de
/// tamanho.
const OVERSIZED_TRIGGER: u64 = 50_000;

/// A API da compactação nativa de um provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeApi {
    /// O bloco `compaction` da Messages API, na Anthropic.
    Anthropic,
    /// O item `compaction` da Responses API, na `OpenAI` e no `ChatGPT` por assinatura.
    Responses,
}

impl NativeApi {
    /// A compactação nativa do modelo no provider, como na referência: a Anthropic nos modelos com
    /// o beta de compactação, a `OpenAI` e o `ChatGPT` em todos.
    fn of(provider: &str, model: &Model) -> Option<Self> {
        match provider {
            "anthropic" if model.betas.iter().any(|beta| beta == ANTHROPIC_BETA) => {
                Some(Self::Anthropic)
            }
            "openai" | "chatgpt" => Some(Self::Responses),
            _ => None,
        }
    }

    /// Se o provider compacta pela API em algum modelo: a Anthropic, a `OpenAI` e o `ChatGPT`.
    fn in_provider(provider: &str) -> bool {
        matches!(provider, "anthropic" | "openai" | "chatgpt")
    }
}

/// O que um [`Method`] devolve.
pub type Pending<'a> = Pin<Box<dyn Future<Output = Compacted> + Send + 'a>>;

/// Um jeito de compactar a thread antes do request, quando o provider não compacta dentro dele:
/// o resumo ([`Summary`]) e o fast-jev-compaction ([`Jev`]).
pub trait Method: Send + Sync {
    /// Como o marcador do método é chamado.
    fn method(&self) -> CompactionMethod;

    /// Como o registro de uso guarda o que o método pede no turno.
    fn billed(&self, turn: &Turn) -> Billed;

    /// Compacta as mensagens do job.
    fn compact<'a>(&'a self, job: Job<'a>) -> Pending<'a>;
}

/// O que um [`Method`] recebe.
pub struct Job<'a> {
    /// O modelo do turno.
    pub model: &'a TurnModel,
    /// O turno em que a compactação acontece.
    pub turn: &'a Turn,
    /// As mensagens que a compactação troca, como o request as leria.
    pub messages: &'a [Message],
    /// O cancelamento do turno.
    pub cancel: &'a CancellationToken,
    /// As instruções dos hooks `PreCompact` para o resumo.
    pub instructions: Option<&'a str>,
    /// O pedido de resumo que continua a conversa da rodada, quando o cache está quente e ela
    /// cabe com o pedido (J35); sem ele, o resumo vai pelo transcript.
    pub conversation: Option<Request>,
    /// O limiar de contexto longo que o pedido de resumo não passa, com a
    /// [`settings::AVOID_LONG_CONTEXT_SETTING`] (J42).
    pub long_context: Option<u64>,
}

/// Para que serve e por onde sai o que um [`Method`] pede, no registro de uso (J24).
pub struct Billed {
    pub purpose: Purpose,
    /// O provider pelo qual os requests saem.
    pub access_provider: String,
    /// O vendor do modelo; sem ele, o dono pelo nome do modelo.
    pub model_provider: Option<String>,
    pub model: String,
    /// Se o uso entra no uso do turno: o do modelo do turno entra, o de outro serviço não.
    pub in_turn: bool,
}

/// Se os requests de uma compactação informaram o uso (J24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measured {
    Yes,
    /// Um request voltou sem uso, como uma resposta do Jev sem `usage`.
    No,
}

/// Como uma compactação terminou. Cada variante traz o uso de cada request que o provider mediu.
pub enum Compacted {
    /// O conteúdo do marcador e se os requests informaram o uso.
    Done {
        content: CompactionContent,
        attempts: Vec<TokenUsage>,
        measured: Measured,
    },
    /// A compactação não aconteceu: falhou ou, no Jev, não valeu.
    Failed {
        message: String,
        attempts: Vec<TokenUsage>,
    },
    /// O turno foi cancelado durante a compactação.
    Cancelled { attempts: Vec<TokenUsage> },
}

/// A compactação de um turno de provider.
pub struct Compactor {
    native: Option<NativeApi>,
    /// O gatilho em tokens, quando o catálogo dá a janela do modelo.
    compact_at: Option<u64>,
    /// A janela útil do modelo, quando o catálogo dá a janela.
    usable: Option<u64>,
    /// The method the settings put before the reference's: Jev (H25) or soft compaction (#168).
    first: Option<Box<dyn Method>>,
    /// Se o resumo pode continuar a conversa da rodada (J35): o modo `conversation` num provider
    /// sem compactação nativa.
    continues: bool,
    /// O limiar de contexto longo do preço do modelo, quando a
    /// [`settings::AVOID_LONG_CONTEXT_SETTING`] o põe no gatilho (J42).
    long_context: Option<u64>,
    /// O request anterior do mesmo modelo na própria thread, que decide se o cache está quente
    /// para o resumo continuar a conversa (J35).
    previous: Option<CacheRequest>,
}

/// O request da rodada, pronto.
pub struct Prepared {
    pub request: Option<Request>,
    /// A última mensagem que o request leva, que uma compactação nativa dele troca.
    pub through: Option<MessageId>,
    /// O uso da compactação feita antes do request.
    pub usage: Option<TokenUsage>,
    /// Se uma compactação (resumo ou Jev) rodou antes do request nesta rodada: o que o modelo vê
    /// mudou, e o turno reenvia o que depende dele, como o bloco de ambientes (J48).
    pub compacted: bool,
    /// Quantos marcadores de compactação a thread tem, com os desta rodada.
    pub compactions: u32,
}

impl Compactor {
    /// A compactação do turno no modelo pelas settings: nativa quando o provider tem, e o resumo
    /// para quando ele não tem ou quando a thread não cabe na janela; com o Jev, o Jev antes deles.
    pub fn for_turn(
        context: &TurnContext,
        model: &TurnModel,
        settings: &CompactionSettings,
        history: Option<&CacheHistory>,
    ) -> Self {
        let provider = &context.turn.model.provider_id;
        let long_context = settings
            .avoid_long_context
            .then(|| {
                pricing::long_context_threshold(
                    &context.inner,
                    provider,
                    &context.turn.model.model_id,
                )
            })
            .flatten();
        Self {
            native: NativeApi::of(provider, &model.model),
            // Without the automatic compaction, the request does not compact at the trigger.
            compact_at: settings
                .automatic
                .then(|| trigger::compact_at(&model.model))
                .flatten(),
            usable: trigger::usable_window(&model.model),
            first: settings.first(context.inner.providers.credentials()),
            continues: settings.summary_request == SummaryRequest::Conversation
                && !NativeApi::in_provider(provider),
            long_context,
            previous: same_thread_previous(history),
        }
    }

    /// O request da rodada, montado por `build` com a thread vista do último marcador.
    ///
    /// Com o Jev, a thread é compactada por ele antes do request que chega ao gatilho; se ele não
    /// compacta, vale o método da referência. Na referência, o provider com compactação nativa
    /// tem o request pedindo a compactação no gatilho, que desce ao mínimo quando ele passa do
    /// limite de tamanho; nos outros, o runtime faz o resumo antes, se o request chegou ao
    /// gatilho. Quando a thread não cabe na janela, o resumo vem antes do request em qualquer
    /// caso. Sem request quando o turno foi cancelado durante a compactação, mas conservando o
    /// uso que ela informou.
    pub async fn prepare(
        &self,
        context: &TurnContext,
        model: &TurnModel,
        transcript: Transcript,
        build: impl Fn(View) -> Request + Sync,
    ) -> Result<Prepared, RuntimeError> {
        let (messages, compactions) = flatten(transcript);
        let through = messages.last().map(|message| message.id);
        let mut pass = Pass::new(messages, compactions, self.native, &build);
        let reference = match &self.first {
            Some(first) => match self
                .preferred_pass(context, model, first.as_ref(), &mut pass, &build)
                .await?
            {
                Plan::Preferred => false,
                Plan::Reference => true,
                Plan::Cancelled => return Ok(pass.cancelled(through)),
            },
            None => true,
        };
        let summary = self
            .summary_pass(context, model, &mut pass, reference, &build)
            .await?;
        if matches!(summary, Ran::Cancelled) {
            return Ok(pass.cancelled(through));
        }
        if reference && self.native.is_some() {
            pass.request.compact_at = self.native_trigger(pass.size);
        }
        Ok(pass.prepared(through))
    }

    /// Tries the configured method before the reference method at the compaction trigger.
    async fn preferred_pass(
        &self,
        context: &TurnContext,
        model: &TurnModel,
        method: &dyn Method,
        pass: &mut Pass,
        build: &Build<'_>,
    ) -> Result<Plan, RuntimeError> {
        if !self.reached(pass.size) {
            return Ok(Plan::Preferred);
        }
        Ok(
            match self.run(context, model, method, pass, false, build).await? {
                Ran::Compacted | Ran::Skipped => Plan::Preferred,
                Ran::Failed(message) => {
                    tracing::info!(%message, method = method.method().as_str(), "compaction fell back to the reference method");
                    if method.method() == CompactionMethod::Jev {
                        context.notify(TurnEvent::JevFallback { message });
                    }
                    Plan::Reference
                }
                Ran::Cancelled => Plan::Cancelled,
            },
        )
    }

    /// Faz o resumo antes do request quando a thread não cabe na janela e, na referência, quando
    /// o request chegou ao gatilho ou passou do limite de tamanho num provider sem compactação
    /// nativa, ou quando passaria do limiar de contexto longo com a
    /// [`settings::AVOID_LONG_CONTEXT_SETTING`] em qualquer provider: a compactação nativa
    /// rodaria dentro do request que passa do limiar (J42).
    async fn summary_pass(
        &self,
        context: &TurnContext,
        model: &TurnModel,
        pass: &mut Pass,
        reference: bool,
        build: &Build<'_>,
    ) -> Result<Ran, RuntimeError> {
        let soft_needs_summary = self.first.as_ref().is_some_and(|method| {
            method.method() == CompactionMethod::Soft
                && (pass.size.oversized || self.crosses_long_context(pass.size))
        });
        let refit = !pass.size.fits(self.usable) || soft_needs_summary;
        let due = refit
            || (reference
                && ((self.native.is_none() && self.reached(pass.size))
                    || self.crosses_long_context(pass.size)));
        if !due {
            return Ok(Ran::Skipped);
        }
        let ran = self
            .run(context, model, &Summary, pass, refit, build)
            .await?;
        if let Ran::Failed(message) = &ran {
            tracing::warn!(%message, "thread compaction failed");
            context.notify(TurnEvent::CompactionFailed {
                message: message.clone(),
            });
        }
        Ok(ran)
    }

    /// Se o request chegou ao gatilho, passou do limite de tamanho ou, com a
    /// [`settings::AVOID_LONG_CONTEXT_SETTING`], passaria do limiar de contexto longo.
    fn reached(&self, size: Size) -> bool {
        size.oversized
            || self.compact_at.is_some_and(|at| size.tokens >= at)
            || self.crosses_long_context(size)
    }

    /// Se o request passaria do limiar de contexto longo que a
    /// [`settings::AVOID_LONG_CONTEXT_SETTING`] põe no gatilho.
    fn crosses_long_context(&self, size: Size) -> bool {
        self.long_context.is_some_and(|limit| size.tokens > limit)
    }

    /// O gatilho que o request pede à compactação nativa: com a
    /// [`settings::AVOID_LONG_CONTEXT_SETTING`], nunca acima do limiar de contexto longo, que fica no
    /// gatilho mais baixo quando é menor que ele.
    fn native_trigger(&self, size: Size) -> Option<u64> {
        let trigger = if size.oversized {
            Some(
                self.compact_at
                    .map_or(OVERSIZED_TRIGGER, |at| at.min(OVERSIZED_TRIGGER)),
            )
        } else {
            self.compact_at
        };
        match self.long_context.map(|limit| limit.max(OVERSIZED_TRIGGER)) {
            Some(limit) => Some(trigger.map_or(limit, |at| at.min(limit))),
            None => trigger,
        }
    }

    /// O pedido de resumo que continua a conversa do request da rodada (J35), quando o resumo
    /// pode continuá-la, o request pede cache, o request anterior do mesmo modelo na própria
    /// thread deixou cache que ainda vale, e a conversa cabe na janela com o pedido.
    fn conversation(
        &self,
        context: &TurnContext,
        pass: &Pass,
        instructions: Option<&str>,
    ) -> Option<Request> {
        if !self.continues || pass.request.prompt_cache.is_none() {
            return None;
        }
        let now = context.inner.clock.now();
        if !self
            .previous
            .as_ref()
            .is_some_and(|previous| previous.warm_at(now, None))
        {
            return None;
        }
        summary::continued(
            &pass.request,
            &context.turn,
            instructions,
            summary::Room {
                usable: self.usable,
                long_context: self.long_context,
            },
        )
    }

    /// Compacta com o método as mensagens até o corte, grava o marcador e monta o request de novo
    /// a partir dele, com o contexto dos hooks. O `PreCompact` dispara antes e pode adiar a
    /// compactação, salvo quando a thread não cabe na janela; o `PostCompact` e o `SessionStart`
    /// com `compact` disparam depois.
    async fn run(
        &self,
        context: &TurnContext,
        model: &TurnModel,
        method: &dyn Method,
        pass: &mut Pass,
        refit: bool,
        build: &Build<'_>,
    ) -> Result<Ran, RuntimeError> {
        let Some(cut) = cut(&pass.messages) else {
            return Ok(Ran::Skipped);
        };
        let through = pass.messages[cut].id;
        let soft = method.method() == CompactionMethod::Soft;
        let compacted = pass.compaction_view(cut, soft, self.native);
        if compacted.through == Some(through) && !refit && !soft {
            // O último marcador já cobre tudo até o corte.
            return Ok(Ran::Skipped);
        }
        let must = !pass.size.fits(self.usable);
        let before = hooks::before(context, method.method(), must).await?;
        if before.postponed {
            return Ok(Ran::Skipped);
        }
        let conversation = if method.method() == CompactionMethod::Summary {
            self.conversation(context, pass, before.instructions.as_deref())
        } else {
            None
        };
        let requested_ttl = conversation
            .as_ref()
            .and_then(|request| request.prompt_cache)
            .map(|cache| cache.ttl);
        let job = Job {
            model,
            turn: &context.turn,
            messages: &compacted.messages,
            cancel: &context.cancel,
            instructions: before.instructions.as_deref(),
            conversation,
            long_context: self.long_context,
        };
        let requested_at = context.inner.clock.now();
        let (ran, attempts) = match method.compact(job).await {
            Compacted::Done {
                content,
                attempts,
                measured,
            } => {
                let marker = record(context, through, content, measured).await?;
                hooks::after(context, &marker).await?;
                pass.messages
                    .extend(session::after_compaction(context).await?);
                pass.add(marker, self.native, build);
                pass.compacted = true;
                (Ran::Compacted, attempts)
            }
            Compacted::Failed { message, attempts } => (Ran::Failed(message), attempts),
            Compacted::Cancelled { attempts } => (Ran::Cancelled, attempts),
        };
        let billed = method.billed(&context.turn);
        let requested = Requested {
            thread: Some(context.turn.thread_id),
            round: Some(context.request_round()),
            purpose: billed.purpose,
            access_provider: billed.access_provider,
            model_provider: billed.model_provider,
            model: billed.model,
            requested_ttl,
            requested_at,
        };
        let spent = usage::record(&context.inner, requested, &attempts).await?;
        if billed.in_turn {
            pass.usage = added(pass.usage, spent);
        }
        Ok(ran)
    }

    /// Grava o marcador da compactação nativa que a rodada recebeu, se ela terminou bem: com as
    /// tools pedidas ou o turno concluído, dispara o `PreCompact` e o `PostCompact` dela e deixa o
    /// `SessionStart` dela para a rodada seguinte. Devolve se gravou um marcador: o que o modelo
    /// vê mudou, e o turno reenvia o que depende dele, como o bloco de ambientes (J48).
    /// Numa rodada refeita, cancelada ou com falha, a compactação inacabada fica de fora.
    pub async fn finish_round(
        context: &TurnContext,
        compacted: Option<CompactionContent>,
        through: Option<MessageId>,
        end: &RoundEnd,
    ) -> Result<bool, RuntimeError> {
        let (Some(content), Some(through)) = (compacted, through) else {
            return Ok(false);
        };
        let finished = matches!(
            end,
            RoundEnd::Tools
                | RoundEnd::Close {
                    state: TurnState::Completed { .. },
                    ..
                }
        );
        if finished {
            let marker = record(context, through, content, Measured::Yes).await?;
            hooks::native(context, &marker).await?;
            context
                .inner
                .sessions
                .mark_compacted(context.turn.thread_id);
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// Quem monta o request da rodada a partir da thread vista dos marcadores.
type Build<'a> = dyn Fn(View) -> Request + Sync + 'a;

/// Which method prepares the request after trying the preferred method.
enum Plan {
    Preferred,
    Reference,
    Cancelled,
}

/// O que uma compactação antes do request fez.
enum Ran {
    Compacted,
    /// Nada a compactar: a thread não tem o que trocar, o último marcador já cobre o corte, ou um
    /// `PreCompact` adiou a compactação para a rodada seguinte.
    Skipped,
    Failed(String),
    Cancelled,
}

/// O request da rodada enquanto as compactações o preparam: as mensagens e os marcadores da
/// thread, o request montado deles, o tamanho dele e o uso das compactações.
struct Pass {
    messages: Vec<Message>,
    compactions: Vec<Compaction>,
    request: Request,
    size: Size,
    usage: Option<TokenUsage>,
    /// Se uma compactação rodou nesta passada.
    compacted: bool,
}

impl Pass {
    fn compaction_view(&self, cut: usize, soft: bool, native: Option<NativeApi>) -> View {
        if soft {
            view::of(self.messages.clone(), &self.compactions, native)
        } else {
            view::of(self.messages[..=cut].to_vec(), &self.compactions, None)
        }
    }

    fn new(
        messages: Vec<Message>,
        compactions: Vec<Compaction>,
        native: Option<NativeApi>,
        build: &Build<'_>,
    ) -> Self {
        let request = build(view::of(messages.clone(), &compactions, native));
        Self {
            size: Size::of(&request),
            messages,
            compactions,
            request,
            usage: None,
            compacted: false,
        }
    }

    /// Acrescenta o marcador e monta o request de novo a partir dele.
    fn add(&mut self, marker: Compaction, native: Option<NativeApi>, build: &Build<'_>) {
        self.compactions.push(marker);
        self.request = build(view::of(self.messages.clone(), &self.compactions, native));
        self.size = Size::of(&self.request);
    }

    fn prepared(self, through: Option<MessageId>) -> Prepared {
        Prepared {
            compactions: self.count(),
            request: Some(self.request),
            through,
            usage: self.usage,
            compacted: self.compacted,
        }
    }

    fn cancelled(self, through: Option<MessageId>) -> Prepared {
        Prepared {
            compactions: self.count(),
            request: None,
            through,
            usage: self.usage,
            compacted: self.compacted,
        }
    }

    fn count(&self) -> u32 {
        u32::try_from(self.compactions.len()).unwrap_or(u32::MAX)
    }
}

/// O tamanho estimado de um request.
#[derive(Debug, Clone, Copy)]
struct Size {
    /// Os tokens de entrada, pela estimativa local de 4 bytes por token.
    tokens: u64,
    /// Se o request passa do limite de tamanho.
    oversized: bool,
}

impl Size {
    fn fits(self, usable: Option<u64>) -> bool {
        usable.is_none_or(|usable| self.tokens < usable)
    }

    fn of(request: &Request) -> Self {
        let bytes = serde_json::to_vec(request).map_or(0, |json| json.len());
        let image_bytes: usize = request
            .messages
            .iter()
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Image(image) => image.data.as_ref(),
                _ => None,
            })
            .map(String::len)
            .sum();
        Self {
            tokens: (bytes as u64).div_ceil(4),
            oversized: bytes.saturating_add(image_bytes) > trigger::REQUEST_LIMIT_BYTES,
        }
    }
}

/// O request anterior do mesmo modelo na própria thread. O da thread mãe tem outro prefixo: com
/// ele, o cache da filha está frio (J35).
fn same_thread_previous(history: Option<&CacheHistory>) -> Option<CacheRequest> {
    history
        .filter(|history| history.relationship == CacheRelationship::SameThread)
        .and_then(|history| history.same_model.clone())
}

/// The messages still visible to this model after applying the saved compaction markers.
pub fn visible_messages(transcript: Transcript, model: &TurnModel) -> Vec<Message> {
    let (messages, compactions) = flatten(transcript);
    view::of(
        messages,
        &compactions,
        NativeApi::of(&model.provider_id, &model.model),
    )
    .messages
}

/// As mensagens e os marcadores da thread, em ordem.
fn flatten(transcript: Transcript) -> (Vec<Message>, Vec<Compaction>) {
    let mut messages = Vec::new();
    let mut compactions = Vec::new();
    for record in transcript.turns {
        messages.extend(record.messages);
        compactions.extend(record.compactions);
    }
    (messages, compactions)
}

/// A posição da última mensagem que a compactação troca: a que vem antes das mensagens da pessoa
/// no fim da thread, como o prompt do turno, que ficam literais. `None` quando não há o que
/// trocar.
fn cut(messages: &[Message]) -> Option<usize> {
    let literal = messages
        .iter()
        .rev()
        .take_while(|message| {
            message.role == Role::User
                && !message
                    .content
                    .iter()
                    .any(|block| matches!(block, trama_core::ContentBlock::ToolResult { .. }))
        })
        .count();
    messages.len().checked_sub(literal + 1)
}

/// Grava o marcador no turno, marcado sem uso quando um request da compactação voltou sem ele, e
/// avisa quem acompanha o turno.
async fn record(
    context: &TurnContext,
    through: MessageId,
    content: CompactionContent,
    measured: Measured,
) -> Result<Compaction, RuntimeError> {
    let turn = context.turn.id;
    let method = content.method();
    let marker = context
        .inner
        .db
        .write(context.turn.thread_id, move |db, version| match measured {
            Measured::Yes => db.record_compaction(turn, through, content.clone(), version),
            Measured::No => {
                db.record_compaction_without_usage(turn, through, content.clone(), version)
            }
        })
        .await?;
    context.notify(TurnEvent::Compacted { method });
    Ok(marker)
}

#[cfg(test)]
#[path = "long_context_tests.rs"]
mod long_context_tests;

#[cfg(test)]
#[path = "previous_tests.rs"]
mod previous_tests;
