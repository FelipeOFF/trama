//! O que as settings decidem da compactação da thread: o método (H25), o pedido de resumo (J35) e
//! o gatilho antes do limiar de contexto longo (J42).

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value};
use trama_core::ThreadId;
use trama_llm::credentials::Credentials;

use super::Method;
use super::jev::{self, Jev, JevSettings};
use super::soft::Soft;
use crate::settings::Origin;
use crate::tools::settings_file;
use crate::{Runtime, RuntimeError, Settings, SettingsError};

/// A setting do método da compactação da thread: `reference`, o padrão, `jev` ou `soft` (#168).
pub const METHOD_SETTING: &str = "compaction.method";

/// A setting do pedido de resumo nos providers sem compactação nativa (J35): `conversation`, o
/// padrão, ou `transcript`.
pub const SUMMARY_REQUEST_SETTING: &str = "compaction.summary_request";

/// A setting que compacta a thread antes de um request passar do limiar de contexto longo do
/// preço do modelo (J42), desligada por padrão.
pub const AVOID_LONG_CONTEXT_SETTING: &str = "compaction.avoid_long_context";

/// The setting that turns the automatic compaction at the trigger on and off (#168).
///
/// It is on by default, as the composer bar's "Automatic Compaction". Off, a request no longer compacts the
/// thread when it reaches the trigger; it still does when the thread does not fit the model's
/// window, when the request passes the size limit, and before the long context threshold with
/// [`AVOID_LONG_CONTEXT_SETTING`].
pub const AUTOMATIC_SETTING: &str = "compaction.automatic";

impl Runtime {
    /// Toggles the automatic trigger in the file that controls it for this thread.
    pub async fn toggle_automatic_compaction(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        let workspace = self
            .inner
            .db
            .run(move |db| db.workspace_root(db.thread(thread)?.workspace_id))
            .await?;
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || -> Result<(), RuntimeError> {
            let settings = inner.live_settings(workspace.as_deref())?;
            let file = match settings.origin_of(|root| {
                root.get("compaction")
                    .is_some_and(|value| value.is_null() || value.get("automatic").is_some())
            }) {
                Some(Origin::File(_, path)) => path,
                Some(Origin::Given) => {
                    return Err(SettingsError::Write {
                        message: "Automatic compaction is overridden for this instance.".to_owned(),
                    }
                    .into());
                }
                None => inner.instance.settings(),
            };
            settings_file::edit(&file, |root| {
                let compaction = root.entry("compaction").or_insert(Value::Null);
                if !compaction.is_object() {
                    *compaction = Value::Object(Map::new());
                }
                if let Value::Object(compaction) = compaction {
                    let active = compaction.get("automatic").and_then(Value::as_bool);
                    compaction.insert("automatic".to_owned(), Value::Bool(!active.unwrap_or(true)));
                }
            })
            .map_err(|message| SettingsError::Write { message })?;
            Ok(())
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?
    }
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
    /// Whether soft compaction is the method.
    soft: bool,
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
            automatic: settings.get(AUTOMATIC_SETTING)?.unwrap_or(true),
            summary_request: settings.get(SUMMARY_REQUEST_SETTING)?.unwrap_or_default(),
            avoid_long_context: settings.get(AVOID_LONG_CONTEXT_SETTING)?.unwrap_or(false),
        })
    }

    /// The method that compacts before the reference's when the settings pick one: Jev, with
    /// the key of the credentials, or soft compaction.
    pub fn first(&self, credentials: Arc<Credentials>) -> Option<Box<dyn Method>> {
        if self.soft {
            return Some(Box::new(Soft));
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
