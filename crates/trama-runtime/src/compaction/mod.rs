//! A compactação da thread no turno de provider (H18, H27).
//!
//! Antes de cada request da rodada, o runtime estima o tamanho do que vai mandar. Na Anthropic e
//! na `OpenAI`, o request pede a compactação nativa no gatilho, e o provider compacta dentro dele;
//! o bloco que volta vira o marcador quando a rodada termina bem. Nos outros providers, e quando a
//! thread nem cabe na janela do modelo, como depois de trocar para um modelo menor, o runtime
//! compacta antes do request com um [`Method`], o resumo, e grava o marcador. Os requests
//! seguintes partem do último marcador que o provider sabe ler; o transcript guardado fica
//! inteiro.

mod summary;
mod trigger;
mod view;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use trama_core::{
    Compaction, CompactionContent, Message, MessageId, Role, TokenUsage, Turn, TurnState,
};
use trama_db::Transcript;
use trama_llm::{CancellationToken, Model, Request};

use crate::model::TurnModel;
use crate::round::{RoundEnd, TurnContext};
use crate::{RuntimeError, TurnEvent};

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
}

/// O que um [`Method`] devolve.
pub type Pending<'a> = Pin<Box<dyn Future<Output = Compacted> + Send + 'a>>;

/// Um jeito de compactar a thread antes do request, quando o provider não compacta dentro dele:
/// o resumo ([`Summary`]) e, depois, o fast-jev-compaction (H24).
pub trait Method: Send + Sync {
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
}

/// Como uma compactação terminou.
pub enum Compacted {
    /// O conteúdo do marcador e o uso do que a compactação pediu ao modelo.
    Done {
        content: CompactionContent,
        usage: Option<TokenUsage>,
    },
    /// A compactação falhou, e o request segue sem ela.
    Failed {
        message: String,
        usage: Option<TokenUsage>,
    },
    /// O turno foi cancelado durante a compactação.
    Cancelled { usage: Option<TokenUsage> },
}

/// A compactação de um turno de provider.
pub struct Compactor {
    native: Option<NativeApi>,
    /// O gatilho em tokens, quando o catálogo dá a janela do modelo.
    compact_at: Option<u64>,
    /// A janela útil do modelo, quando o catálogo dá a janela.
    usable: Option<u64>,
    method: Arc<dyn Method>,
}

/// O request da rodada, pronto.
pub struct Prepared {
    pub request: Option<Request>,
    /// A última mensagem que o request leva, que uma compactação nativa dele troca.
    pub through: Option<MessageId>,
    /// O uso da compactação feita antes do request.
    pub usage: Option<TokenUsage>,
}

impl Compactor {
    /// A compactação do turno no modelo: nativa quando o provider tem, e o resumo para quando ele
    /// não tem ou quando a thread não cabe na janela.
    pub fn for_turn(turn: &Turn, model: &TurnModel) -> Self {
        Self {
            native: NativeApi::of(&turn.model.provider_id, &model.model),
            compact_at: trigger::compact_at(&model.model),
            usable: trigger::usable_window(&model.model),
            method: Arc::new(Summary),
        }
    }

    /// O request da rodada, montado por `build` com a thread vista do último marcador.
    ///
    /// No provider com compactação nativa, o request pede a compactação no gatilho, que desce ao
    /// mínimo quando ele passa do limite de tamanho. Nos outros, e quando a thread não cabe na
    /// janela, o runtime compacta antes, se o request chegou ao gatilho, e monta o request de
    /// novo do marcador novo. Sem request quando o turno foi cancelado durante a compactação,
    /// mas conservando o uso que ela informou.
    pub async fn prepare(
        &self,
        context: &TurnContext,
        model: &TurnModel,
        transcript: Transcript,
        build: impl Fn(View) -> Request,
    ) -> Result<Prepared, RuntimeError> {
        let (messages, mut compactions) = flatten(transcript);
        let through = messages.last().map(|message| message.id);
        let mut request = build(view::of(messages.clone(), &compactions, self.native));
        let mut size = Size::of(&request);
        let mut usage = None;
        if self.due(size) {
            match self
                .compact(
                    context,
                    model,
                    &messages,
                    &compactions,
                    !size.fits(self.usable),
                )
                .await?
            {
                Step::Compacted { marker, used } => {
                    compactions.push(marker);
                    usage = used;
                    request = build(view::of(messages, &compactions, self.native));
                    size = Size::of(&request);
                }
                Step::Skipped { used } => usage = used,
                Step::Cancelled { used } => {
                    return Ok(Prepared {
                        request: None,
                        through,
                        usage: used,
                    });
                }
            }
        }
        if self.native.is_some() {
            request.compact_at = self.native_trigger(size);
        }
        Ok(Prepared {
            request: Some(request),
            through,
            usage,
        })
    }

    /// Se a thread é compactada antes do request: quando ela não cabe na janela útil e, no
    /// provider sem compactação nativa, quando o request chega ao gatilho ou passa do limite de
    /// tamanho.
    fn due(&self, size: Size) -> bool {
        let reached = size.oversized || self.compact_at.is_some_and(|at| size.tokens >= at);
        !size.fits(self.usable) || (self.native.is_none() && reached)
    }

    /// O gatilho que o request pede à compactação nativa.
    fn native_trigger(&self, size: Size) -> Option<u64> {
        if size.oversized {
            Some(
                self.compact_at
                    .map_or(OVERSIZED_TRIGGER, |at| at.min(OVERSIZED_TRIGGER)),
            )
        } else {
            self.compact_at
        }
    }

    /// Compacta com o método as mensagens até o corte e grava o marcador.
    async fn compact(
        &self,
        context: &TurnContext,
        model: &TurnModel,
        messages: &[Message],
        compactions: &[Compaction],
        refit: bool,
    ) -> Result<Step, RuntimeError> {
        let Some(cut) = cut(messages) else {
            return Ok(Step::Skipped { used: None });
        };
        let through = messages[cut].id;
        let compacted = view::of(messages[..=cut].to_vec(), compactions, None);
        if compacted.through == Some(through) && !refit {
            // O último marcador já troca tudo até o corte.
            return Ok(Step::Skipped { used: None });
        }
        let job = Job {
            model,
            turn: &context.turn,
            messages: &compacted.messages,
            cancel: &context.cancel,
        };
        match self.method.compact(job).await {
            Compacted::Done { content, usage } => {
                let marker = record(context, through, content).await?;
                Ok(Step::Compacted {
                    marker,
                    used: usage,
                })
            }
            Compacted::Failed { message, usage } => {
                tracing::warn!(%message, "thread compaction failed");
                context.notify(TurnEvent::CompactionFailed { message });
                Ok(Step::Skipped { used: usage })
            }
            Compacted::Cancelled { usage } => Ok(Step::Cancelled { used: usage }),
        }
    }

    /// Grava o marcador da compactação nativa que a rodada recebeu, se ela terminou bem: com as
    /// tools pedidas ou o turno concluído. Numa rodada refeita, cancelada ou com falha, a
    /// compactação inacabada fica de fora.
    pub async fn finish_round(
        context: &TurnContext,
        compacted: Option<CompactionContent>,
        through: Option<MessageId>,
        end: &RoundEnd,
    ) -> Result<(), RuntimeError> {
        let (Some(content), Some(through)) = (compacted, through) else {
            return Ok(());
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
            record(context, through, content).await?;
        }
        Ok(())
    }
}

/// O que a compactação antes do request fez.
enum Step {
    Compacted {
        marker: Compaction,
        used: Option<TokenUsage>,
    },
    Skipped {
        used: Option<TokenUsage>,
    },
    Cancelled {
        used: Option<TokenUsage>,
    },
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
        Self {
            tokens: (bytes as u64).div_ceil(4),
            oversized: bytes > trigger::REQUEST_LIMIT_BYTES,
        }
    }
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

/// A posição da última mensagem que o resumo troca: a que vem antes das mensagens da pessoa no
/// fim da thread, como o prompt do turno, que ficam literais. `None` quando não há o que trocar.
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

/// Grava o marcador no turno e avisa quem acompanha o turno.
async fn record(
    context: &TurnContext,
    through: MessageId,
    content: CompactionContent,
) -> Result<Compaction, RuntimeError> {
    let turn = context.turn.id;
    let method = content.method();
    let marker = context
        .inner
        .db
        .write(context.turn.thread_id, move |db, version| {
            db.record_compaction(turn, through, content.clone(), version)
        })
        .await?;
    context.notify(TurnEvent::Compacted { method });
    Ok(marker)
}
