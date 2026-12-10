//! O pedido auxiliar (H19): um request de uma resposta só, ao lado do turno, como o do título da
//! thread e o dos hooks `prompt` (I16).
//!
//! O pedido usa o modelo da thread; num provider sem pedido auxiliar, como a assinatura do
//! `ChatGPT` e os providers custom, usa o modelo padrão: o da setting `model`, se o provider dele
//! aceita, senão o do catálogo do primeiro provider com credencial que aceita.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use tokio::sync::watch;
use tokio::task::{Id, JoinSet};
use trama_core::{ContentBlock, ModelRef, StopReason, ThreadId};
use trama_db::RequestRound;
use trama_llm::{EventStream, Outcome, Request, StreamEnd, StreamEvent};

use crate::model::{self, MODEL_SETTING, ModelSpec, TurnModel};
use crate::providers::{self, DefaultModel};
use crate::runtime::Inner;
use crate::usage::{self, Attempts, Requested};
use crate::{RuntimeError, thread_title::SentModel};
use crate::{Settings, SettingsError};

/// The auxiliary requests under way in the runtime, beside the turns: the thread titles (H19)
/// and the turn summaries (#171), each set on its own.
#[derive(Debug, Default)]
pub struct AuxiliaryRequests {
    tasks: Mutex<Tasks>,
}

#[derive(Debug, Default)]
struct Tasks {
    running: JoinSet<()>,
    pending: HashMap<Id, (ThreadId, watch::Receiver<()>)>,
}

impl AuxiliaryRequests {
    /// Runs the request of the thread, under the redaction of the runtime, until it ends or the
    /// last clone of the runtime goes.
    pub fn spawn(
        &self,
        redactions: trama_core::Redactions,
        thread: ThreadId,
        request: impl Future<Output = ()> + Send + 'static,
    ) {
        let mut tasks = self.lock();
        while let Some(result) = tasks.running.try_join_next_with_id() {
            let id = result.map_or_else(|error| error.id(), |(id, ())| id);
            tasks.pending.remove(&id);
        }
        let (done, finished) = watch::channel(());
        let task = tasks
            .running
            .spawn(crate::redaction::CURRENT.scope(redactions, async move {
                request.await;
                drop(done);
            }));
        tasks.pending.insert(task.id(), (thread, finished));
    }

    /// Espera os pedidos em andamento, inclusive os que começarem durante a espera.
    pub async fn wait(&self, thread: Option<ThreadId>) {
        loop {
            let pending: Vec<_> = self
                .lock()
                .pending
                .values()
                .filter(|(owner, done)| {
                    thread.is_none_or(|thread| thread == *owner) && done.has_changed().is_ok()
                })
                .map(|(_, done)| done.clone())
                .collect();
            if pending.is_empty() {
                return;
            }
            for mut done in pending {
                let _ = done.changed().await;
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Tasks> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether the provider is an external agent's (the Claude Agent or one the settings declare,
/// ACP): its thread's content never goes to another model, so no auxiliary request reads it.
pub fn is_external_agent(settings: &Settings, provider: &str) -> Result<bool, SettingsError> {
    crate::agents::external(settings, provider)
}

/// The values of a provider's Fast model that are not one of its models (L195).
pub const PARENT_MODEL: &str = "parent_model";
pub const GLOBAL: &str = "global";
pub const UNAVAILABLE: &str = "unavailable";

/// The roles of a provider in the settings.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderRoles {
    fast: Option<String>,
}

/// The Fast model of the provider `id` (L195): `parent_model`, `global`, `unavailable` or the id
/// of one of its models; none without the setting.
pub fn fast_model(settings: &Settings, id: &str) -> Result<Option<String>, SettingsError> {
    let roles: Option<ProviderRoles> =
        settings.get_at(&["model_preferences", "provider_roles", id])?;
    Ok(roles
        .and_then(|roles| roles.fast)
        .filter(|fast| !fast.trim().is_empty()))
}

/// O modelo do pedido auxiliar de uma thread no modelo `sent`. Com o Fast model do provider dela
/// (L195), um modelo do provider vale para o pedido; `parent_model`, o da thread; `global`, o
/// padrão. Sem ele, ou com `unavailable`, vale a H19: o da thread, se o provider dele aceita
/// pedido auxiliar; senão, o padrão. `None` quando nenhum modelo aceita, ou quando o modelo da
/// thread não ficou pronto. O `Err` interno é a falha do catálogo do modelo escolhido.
pub async fn model(
    inner: &Inner,
    settings: &Settings,
    sent: &ModelRef,
    known: SentModel,
) -> Result<Result<Option<TurnModel>, String>, RuntimeError> {
    if let Some(fast) = fast_choice(inner, settings, sent).await? {
        return Ok(fast);
    }
    let chosen = if providers::accepts_auxiliary(&sent.provider_id) {
        match known {
            SentModel::Ready(model) => return Ok(Ok(Some(model))),
            SentModel::Unusable => return Ok(Ok(None)),
            SentModel::Unprepared => DefaultModel {
                spec: ModelSpec {
                    effort: sent.effort,
                    ..ModelSpec::new(&sent.provider_id, &sent.model_id)
                },
                listed: None,
            },
        }
    } else {
        match default(inner, settings).await? {
            Some(chosen) => chosen,
            None => return Ok(Ok(None)),
        }
    };
    prepared(inner, settings, &chosen.spec, chosen.listed).await
}

/// The model of the provider's Fast model (L195), when it names one: `global`, or a model of a
/// provider that accepts auxiliary requests. `None` leaves the request to the H19.
async fn fast_choice(
    inner: &Inner,
    settings: &Settings,
    sent: &ModelRef,
) -> Result<Option<Result<Option<TurnModel>, String>>, RuntimeError> {
    let chosen = match fast_model(settings, &sent.provider_id)?.as_deref() {
        Some(GLOBAL) => default(inner, settings).await?,
        Some(model)
            if providers::accepts_auxiliary(&sent.provider_id)
                && ![PARENT_MODEL, UNAVAILABLE].contains(&model) =>
        {
            Some(DefaultModel {
                spec: ModelSpec::new(&sent.provider_id, model),
                listed: None,
            })
        }
        _ => return Ok(None),
    };
    Ok(Some(match chosen {
        Some(chosen) => prepared(inner, settings, &chosen.spec, chosen.listed).await?,
        None => Ok(None),
    }))
}

/// O modelo padrão que aceita pedido auxiliar: o das settings, senão o do catálogo do primeiro
/// provider com credencial que aceita.
pub async fn default(
    inner: &Inner,
    settings: &Settings,
) -> Result<Option<DefaultModel>, RuntimeError> {
    if let Some(spec) = settings.get::<ModelSpec>(MODEL_SETTING)?
        && providers::accepts_auxiliary(&spec.provider)
    {
        return Ok(Some(DefaultModel { spec, listed: None }));
    }
    inner.providers.auxiliary_default(settings).await
}

/// O modelo pronto, ou a falha do catálogo dele.
pub async fn prepared(
    inner: &Inner,
    settings: &Settings,
    spec: &ModelSpec,
    listed: Option<trama_llm::Model>,
) -> Result<Result<Option<TurnModel>, String>, RuntimeError> {
    Ok(model::prepare(&inner.providers, settings, spec, listed)
        .await?
        .map(Some)
        .map_err(|failure| failure.api_error()))
}

/// De onde sai um pedido auxiliar, para o registro de uso: a thread e, quando ele sai de um
/// turno, a rodada.
#[derive(Debug, Clone, Copy)]
pub struct Origin {
    pub thread: Option<ThreadId>,
    pub round: Option<RequestRound>,
}

/// Manda o pedido e devolve os blocos da resposta, que precisa terminar por conta própria; senão,
/// o motivo. Cada tentativa que o provider mediu fica no registro de uso com o `purpose` do
/// pedido, também quando ele falha depois de o provider informar o uso (J24, J26).
pub async fn answer(
    inner: &Inner,
    origin: Origin,
    model: &TurnModel,
    request: Request,
) -> Result<Vec<ContentBlock>, String> {
    let requested = Requested {
        thread: origin.thread,
        round: origin.round,
        purpose: request.purpose,
        access_provider: model.provider_id.to_string(),
        model_provider: None,
        model: request.model.clone(),
        requested_ttl: request.prompt_cache.map(|cache| cache.ttl),
        requested_at: inner.clock.now(),
    };
    let stream = model
        .provider
        .stream(request, trama_llm::CancellationToken::new());
    let (end, attempts) = drain(stream).await;
    usage::record(inner, requested, &attempts)
        .await
        .map_err(|error| format!("não foi possível gravar o uso do pedido: {error}"))?;
    let end = end.ok_or_else(|| "o stream parou sem o fim".to_owned())?;
    match end.outcome {
        Outcome::Completed {
            stop: StopReason::EndTurn | StopReason::StopSequence,
        } => Ok(end.content),
        Outcome::Failed(failure) => Err(failure.api_error()),
        unfinished => Err(format!("o pedido terminou como {unfinished:?}")),
    }
}

/// Lê o stream até o fim e devolve o fim, se ele veio, e o uso de cada tentativa que o provider
/// mediu: o que o fim informou ou, sem fim, o das tentativas descartadas até ali.
pub async fn drain(mut stream: EventStream) -> (Option<StreamEnd>, Attempts) {
    let mut attempts = Vec::new();
    let mut end = None;
    while let Some(event) = stream.next().await {
        match event {
            StreamEvent::Retrying { usage, .. } => attempts.extend(usage),
            StreamEvent::End(last) => {
                attempts.clone_from(&last.attempts);
                end = Some(last);
            }
            _ => {}
        }
    }
    (
        end,
        Attempts {
            tokens: attempts,
            metered_api: stream.metered_api(),
        },
    )
}

/// O texto dos blocos de texto da resposta, juntos.
pub fn text(content: &[ContentBlock]) -> String {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}
