//! O que as settings decidem da compactação da thread: o método (H25), o pedido de resumo (J35) e
//! o gatilho antes do limiar de contexto longo (J42).

use std::sync::Arc;

use serde::Deserialize;
use trama_core::ThreadId;
use trama_db::{CompactionMode, CompactionModes};
use trama_llm::credentials::Credentials;

use super::Method;
use super::jev::{self, Jev, JevSettings};
use super::soft::{
    DEFAULT_MAX_BYTES, MAX_BYTES_SETTING, SUBAGENT_DEFAULT_MAX_BYTES, SUBAGENT_MAX_BYTES_SETTING,
    Soft,
};
use crate::{Runtime, RuntimeError, Settings, SettingsError};

/// A setting do método da compactação da thread: `reference`, o padrão, `jev` ou `soft` (#168).
pub const METHOD_SETTING: &str = "compaction.method";

/// A setting do pedido de resumo nos providers sem compactação nativa (J35): `conversation`, o
/// padrão, ou `transcript`.
pub const SUMMARY_REQUEST_SETTING: &str = "compaction.summary_request";

/// A setting que compacta a thread antes de um request passar do limiar de contexto longo do
/// preço do modelo (J42), desligada por padrão.
pub const AVOID_LONG_CONTEXT_SETTING: &str = "compaction.avoid_long_context";

/// The setting that gives the default of the automatic compaction at the trigger (#168, #180).
///
/// Each thread turns its own on and off with the composer bar's "Automatic Compaction". A new
/// thread copies the setting when it is created (#181), so a change reaches only the threads
/// created after it; a thread from before the copy that never changed its mode follows the
/// setting. It is on by default. Off, a request no
/// longer compacts the thread when it reaches the trigger; it still does when the thread does not
/// fit the model's window, when the request passes the size limit, and before the long context
/// threshold with [`AVOID_LONG_CONTEXT_SETTING`].
pub const AUTOMATIC_SETTING: &str = "compaction.automatic";

impl Runtime {
    /// Turns the automatic compaction of the thread on or off, for this thread alone (#180).
    pub async fn toggle_automatic_compaction(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.toggle_compaction_mode(thread, CompactionMode::Automatic)
            .await
    }

    /// Turns the soft compaction of the thread on or off ("Soft Compaction", #180): on, the
    /// thread compacts by trimming old tool results to the budget, at the trigger and with
    /// "Compact Now".
    pub async fn toggle_soft_compaction(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.toggle_compaction_mode(thread, CompactionMode::Soft)
            .await
    }

    async fn toggle_compaction_mode(
        &self,
        thread: ThreadId,
        mode: CompactionMode,
    ) -> Result<(), RuntimeError> {
        let workspace = self
            .inner
            .db
            .run(move |db| db.workspace_root(db.thread(thread)?.workspace_id))
            .await?;
        let inner = self.inner.clone();
        let defaults = tokio::task::spawn_blocking(move || -> Result<_, RuntimeError> {
            let settings = inner.live_settings(workspace.as_deref())?;
            Ok(CompactionSettings::read(&settings)?)
        })
        .await
        .map_err(|_| RuntimeError::Stopped)??;
        let default = match mode {
            CompactionMode::Automatic => defaults.automatic,
            CompactionMode::Soft => defaults.soft,
        };
        self.inner
            .db
            .run(move |db| db.toggle_compaction_mode(thread, mode, default))
            .await?;
        Ok(())
    }
}

/// Copies the setting of the automatic compaction into a thread just created (#181), as the
/// reference's `initialize_new_thread_settings`: a later change of the setting reaches only the
/// threads created after it. A thread whose settings cannot be read keeps following the setting.
pub async fn adopt_automatic_default(inner: &crate::runtime::Inner, thread: ThreadId) {
    let adopted = async {
        let workspace = inner
            .db
            .run(move |db| db.workspace_root(db.thread(thread)?.workspace_id))
            .await?;
        let settings = inner.live_settings(workspace.as_deref())?;
        let automatic = CompactionSettings::read(&settings)?.automatic;
        inner
            .db
            .run(move |db| db.adopt_automatic_compaction(thread, automatic))
            .await?;
        Ok::<_, RuntimeError>(())
    };
    if let Err(error) = adopted.await {
        tracing::warn!(%thread, %error, "could not copy the default of the automatic compaction");
    }
}

/// What the settings and the thread's own modes decide of its compaction (#180).
pub async fn thread_compaction(
    inner: &crate::runtime::Inner,
    thread: ThreadId,
    settings: &Settings,
) -> Result<CompactionSettings, RuntimeError> {
    let (modes, subagent) = inner
        .db
        .run(move |db| {
            Ok((
                db.compaction_modes(thread)?,
                db.subagent_parent(thread)?.is_some(),
            ))
        })
        .await?;
    Ok(CompactionSettings::read(settings)?.for_thread(modes, subagent))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MethodName {
    #[default]
    Reference,
    Jev,
    Soft,
}

/// Como o resumo pede ao modelo, nos providers sem compactação nativa (J35).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryRequest {
    /// Continua a conversa da rodada, com o mesmo prefixo e o marcador de cache, quando o cache
    /// está quente; senão, o transcript.
    #[default]
    Conversation,
    /// Sempre o transcript em texto numa mensagem só.
    Transcript,
}

/// O que as settings decidem da compactação da thread.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionSettings {
    /// Os parâmetros do Jev, quando ele é o método.
    jev: Option<Box<JevSettings>>,
    /// Whether soft compaction is the method: the setting picks it, or the thread turned it on.
    pub soft: bool,
    /// The budget of soft compaction, in bytes (#180): the thread's, once [`Self::for_thread`]
    /// knows whether it is a subagent's (#181).
    pub soft_max_bytes: usize,
    /// The budget of soft compaction in a subagent's thread, in bytes (#181).
    pub subagent_soft_max_bytes: usize,
    /// The [`AUTOMATIC_SETTING`].
    pub automatic: bool,
    /// A [`SUMMARY_REQUEST_SETTING`].
    pub summary_request: SummaryRequest,
    /// A [`AVOID_LONG_CONTEXT_SETTING`].
    pub avoid_long_context: bool,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        Self {
            jev: None,
            soft: false,
            soft_max_bytes: DEFAULT_MAX_BYTES,
            subagent_soft_max_bytes: SUBAGENT_DEFAULT_MAX_BYTES,
            automatic: true,
            summary_request: SummaryRequest::default(),
            avoid_long_context: false,
        }
    }
}

impl CompactionSettings {
    /// O método e os parâmetros do Jev; um valor que não serve é recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let method: MethodName = settings.get(METHOD_SETTING)?.unwrap_or_default();
        let jev = jev::read_settings(settings)?;
        Ok(Self {
            jev: (method == MethodName::Jev).then(|| Box::new(jev)),
            soft: method == MethodName::Soft,
            // Each budget keeps the reference's ceiling, also when a value given in the moment,
            // which the schema does not check, passes it.
            soft_max_bytes: settings
                .get::<usize>(MAX_BYTES_SETTING)?
                .map_or(DEFAULT_MAX_BYTES, |bytes| bytes.min(DEFAULT_MAX_BYTES)),
            subagent_soft_max_bytes: settings
                .get::<usize>(SUBAGENT_MAX_BYTES_SETTING)?
                .map_or(SUBAGENT_DEFAULT_MAX_BYTES, |bytes| {
                    bytes.min(SUBAGENT_DEFAULT_MAX_BYTES)
                }),
            automatic: settings.get(AUTOMATIC_SETTING)?.unwrap_or(true),
            summary_request: settings.get(SUMMARY_REQUEST_SETTING)?.unwrap_or_default(),
            avoid_long_context: settings.get(AVOID_LONG_CONTEXT_SETTING)?.unwrap_or(false),
        })
    }

    /// The settings with the modes the thread chose in place of their defaults (#180): soft
    /// compaction on comes before Jev, and off leaves the reference's method or Jev. A subagent's
    /// thread trims to its own budget, as the reference's child thread (#181).
    #[must_use]
    pub fn for_thread(mut self, modes: CompactionModes, subagent: bool) -> Self {
        self.automatic = modes.automatic.unwrap_or(self.automatic);
        self.soft = modes.soft.unwrap_or(self.soft);
        if subagent {
            self.soft_max_bytes = self.subagent_soft_max_bytes;
        }
        self
    }

    /// Soft compaction, to the budget of the settings.
    pub const fn soft_method(&self) -> Soft {
        Soft::new(self.soft_max_bytes)
    }

    /// The method that compacts before the reference's when the settings pick one: soft
    /// compaction, or Jev, with the key of the credentials.
    pub fn first(&self, credentials: Arc<Credentials>) -> Option<Box<dyn Method>> {
        if self.soft {
            return Some(Box::new(self.soft_method()));
        }
        self.jev(credentials)
            .map(|jev| Box::new(jev) as Box<dyn Method>)
    }

    /// O Jev, quando as settings o escolhem, com a chave das credenciais.
    pub fn jev(&self, credentials: Arc<Credentials>) -> Option<Jev> {
        self.jev
            .as_deref()
            .map(|settings| Jev::new(settings.clone(), credentials))
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
