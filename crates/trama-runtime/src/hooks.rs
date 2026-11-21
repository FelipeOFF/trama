//! Os hooks no turno de provider (I02, I05, I09, I17, I19 do grill do M4b).
//!
//! O runtime monta um [`Engine`] por processo: os hooks começam com o ambiente do processo, sem as
//! variáveis que guardam credenciais de provider, e os valores dessas variáveis somem dos textos
//! que um hook devolve. Cada rodada relê os hooks das settings (H53): o bloco `hooks` de cada
//! arquivo, da instância e do workspace, somados, ou nenhum com `disableAllHooks`.
//!
//! [`Hooks::fire`] dispara um evento na thread do turno, e cada aviso do disparo sai para quem
//! acompanha o turno em [`TurnEvent::Hook`] assim que o hook termina, também sem os valores do
//! cofre com a redação ligada (I51). Quem dispara guarda os avisos no transcript, junto do que o
//! evento mudou.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;
use trama_core::{HookEvent, ThreadId};
use trama_extensions::{HookCatalog, HookOrigin};
use trama_hooks::{Engine, Firing, Outcome, Session};
use trama_llm::{CancellationToken, credentials};

use crate::options::EnvLookup;
use crate::runtime::Inner;
use crate::secrets::Secrets;
use crate::{Settings, SettingsScope, TurnEvent};

/// A setting dos hooks, no schema do Claude Code (I17).
pub const HOOKS_SETTING: &str = "hooks";

/// A setting que desliga todos os hooks.
pub const DISABLE_ALL_HOOKS_SETTING: &str = "disableAllHooks";

/// O motor de hooks do processo: o ambiente sem as credenciais dos providers, com o HOME do
/// runtime quando ele tem um, e os valores dessas credenciais na redação.
pub fn engine(env: &EnvLookup, home: Option<&Path>) -> Engine {
    let secrets = credentials::credential_env_vars().filter_map(|name| env(name));
    Engine::new(environment(std::env::vars_os(), home)).redacting(secrets)
}

/// O ambiente dos hooks a partir das variáveis do processo: sem as que guardam credenciais de
/// provider, e com o HOME do runtime quando ele tem um.
fn environment(
    vars: impl Iterator<Item = (OsString, OsString)>,
    home: Option<&Path>,
) -> Vec<(OsString, OsString)> {
    let mut environment: Vec<(OsString, OsString)> = vars
        .filter(|(name, _)| !is_credential(name) && (home.is_none() || name != "HOME"))
        .collect();
    if let Some(home) = home {
        environment.push(("HOME".into(), home.as_os_str().to_owned()));
    }
    environment
}

fn is_credential(name: &OsString) -> bool {
    credentials::credential_env_vars().any(|var| name == var)
}

/// Os hooks das settings: o bloco `hooks` de cada arquivo, do que vale menos para o que vale mais,
/// somados, e os problemas dos que ficaram de fora. Com `disableAllHooks`, nenhum.
pub fn catalog(settings: &Settings) -> (HookCatalog, Vec<String>) {
    let mut catalog = HookCatalog::default();
    if settings
        .get::<bool>(DISABLE_ALL_HOOKS_SETTING)
        .ok()
        .flatten()
        .unwrap_or(false)
    {
        return (catalog, Vec::new());
    }
    let mut problems = Vec::new();
    for (scope, file, hooks) in settings.each_file(HOOKS_SETTING) {
        let origin = match scope {
            SettingsScope::Instance => HookOrigin::Instance(file.to_path_buf()),
            SettingsScope::Workspace => HookOrigin::Workspace(file.to_path_buf()),
        };
        problems.extend(catalog.add(&origin, hooks).iter().map(ToString::to_string));
    }
    (catalog, problems)
}

/// Os hooks de um turno numa thread: o motor do processo, os hooks que valem na rodada e para
/// onde vão os avisos.
#[derive(Debug, Clone)]
pub struct Hooks {
    engine: Arc<Engine>,
    catalog: Arc<HookCatalog>,
    session: Session,
    events: mpsc::UnboundedSender<TurnEvent>,
    /// O cofre, cujos valores com a redação ligada saem dos avisos.
    secrets: Secrets,
}

impl Hooks {
    /// Os hooks da thread `thread`, cujo checkout está em `root`, com o motor do processo, ou
    /// `None` sem nenhum hook. Os avisos saem sem os valores do cofre com a redação ligada.
    pub fn new(
        inner: &Inner,
        catalog: Arc<HookCatalog>,
        thread: ThreadId,
        root: PathBuf,
        events: mpsc::UnboundedSender<TurnEvent>,
    ) -> Option<Self> {
        (!catalog.is_empty()).then(|| Self {
            engine: Arc::clone(&inner.hooks),
            catalog,
            session: Session {
                id: thread.to_string(),
                root,
            },
            events,
            secrets: inner.secrets.clone(),
        })
    }

    /// A raiz do checkout da thread.
    pub fn root(&self) -> &Path {
        &self.session.root
    }

    /// Dispara o evento e manda cada aviso a quem acompanha o turno.
    pub async fn fire(&self, firing: &Firing, cancel: &CancellationToken) -> Outcome {
        let mut outcome = self
            .engine
            .fire(self.catalog.hooks(), &self.session, firing, cancel)
            .await;
        let redactions = self.secrets.redactions();
        outcome.notices = std::mem::take(&mut outcome.notices)
            .into_iter()
            .map(|notice| redactions.hook_notice(notice))
            .collect();
        for notice in &outcome.notices {
            tracing::debug!(event = %notice.event, kind = ?notice.kind, "hook changed the turn");
            let _ = self.events.send(TurnEvent::Hook(notice.clone()));
        }
        outcome
    }
}

/// O contexto de um hook como o modelo o lê: um lembrete de sistema, com as tags de lembrete do
/// texto escapadas, como no Claude Code.
pub fn reminder(event: HookEvent, text: &str) -> String {
    let text = text
        .replace("<system-reminder", "&lt;system-reminder")
        .replace("</system-reminder", "&lt;/system-reminder");
    format!("<system-reminder>\n{event} hook additional context: {text}\n</system-reminder>")
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
