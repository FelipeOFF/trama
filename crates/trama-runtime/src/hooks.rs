//! Os hooks no turno de provider (I02, I05, I09, I17, I19 do grill do M4b).
//!
//! O runtime monta um [`Engine`] por processo: os hooks começam com o ambiente do processo, sem as
//! variáveis que guardam credenciais de provider, e os valores dessas variáveis somem dos textos
//! que um hook devolve. Cada rodada relê os hooks (H53): o bloco `hooks` de cada arquivo de
//! settings do Trama e do Claude Code, somados, ou nenhum com `disableAllHooks`.
//!
//! [`Hooks::fire`] dispara um evento na thread do turno, e cada aviso do disparo sai para quem
//! acompanha o turno em [`TurnEvent::Hook`] assim que o hook termina. Quem dispara guarda os
//! avisos no transcript, junto do que o evento mudou.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;
use trama_core::ThreadId;
use trama_extensions::{ClaudeSettings, Homes, HookCatalog, HookOrigin};
use trama_hooks::{Engine, Firing, Outcome, Session};
use trama_llm::{CancellationToken, credentials};

use crate::options::EnvLookup;
use crate::{Settings, SettingsScope, TurnEvent};

/// A setting dos hooks, no schema do Claude Code (I17).
pub const HOOKS_SETTING: &str = "hooks";

/// A setting que desliga todos os hooks.
pub const DISABLE_ALL_HOOKS_SETTING: &str = "disableAllHooks";

/// A setting que liga as fontes do Claude Code: os hooks do `~/.claude/settings.json` e do
/// `.claude/settings.json` e do `.claude/settings.local.json` do checkout (I05).
pub const CLAUDE_CODE_SETTING: &str = "claude_code.enabled";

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

/// Os hooks que valem num checkout: os das settings do Trama e, com [`CLAUDE_CODE_SETTING`]
/// ligada, os dos arquivos do Claude Code, somados da fonte que vale mais para a que vale menos, e
/// o que ficou de fora deles. Com o `disableAllHooks`, nenhum.
///
/// O `disableAllHooks` segue a precedência do Claude Code, com as settings do Trama na frente dos
/// arquivos dele, como a camada de flag: o workspace, a instância, o `.claude/settings.local.json`,
/// o `.claude/settings.json` e o `~/.claude/settings.json`. Vale o da primeira fonte que o define.
pub fn catalog(
    settings: &Settings,
    home: Option<&Path>,
    checkout: &Path,
) -> (HookCatalog, Vec<String>) {
    let claude = settings
        .get::<bool>(CLAUDE_CODE_SETTING)
        .ok()
        .flatten()
        .unwrap_or(true)
        .then(|| ClaudeSettings::read(home.map(Homes::new).as_ref(), checkout));
    let disabled = match settings
        .get::<bool>(DISABLE_ALL_HOOKS_SETTING)
        .ok()
        .flatten()
    {
        Some(disabled) => disabled,
        None => claude
            .as_ref()
            .and_then(ClaudeSettings::disable_all_hooks)
            .is_some_and(|(disabled, _)| disabled),
    };
    let mut catalog = HookCatalog::default();
    if disabled {
        return (catalog, Vec::new());
    }
    let mut problems = Vec::new();
    for (scope, file, hooks) in settings.each_file(HOOKS_SETTING).into_iter().rev() {
        let origin = match scope {
            SettingsScope::Instance => HookOrigin::Instance(file.to_path_buf()),
            SettingsScope::Workspace => HookOrigin::Workspace(file.to_path_buf()),
        };
        problems.extend(catalog.add(&origin, hooks).iter().map(ToString::to_string));
    }
    if let Some(claude) = &claude {
        problems.extend(claude.problems().iter().map(ToString::to_string));
        problems.extend(
            claude
                .add_hooks(&mut catalog)
                .iter()
                .map(ToString::to_string),
        );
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
}

impl Hooks {
    /// Os hooks da thread `thread`, cujo checkout está em `root`, ou `None` sem nenhum hook.
    pub fn new(
        engine: Arc<Engine>,
        catalog: Arc<HookCatalog>,
        thread: ThreadId,
        root: PathBuf,
        events: mpsc::UnboundedSender<TurnEvent>,
    ) -> Option<Self> {
        (!catalog.is_empty()).then(|| Self {
            engine,
            catalog,
            session: Session {
                id: thread.to_string(),
                root,
            },
            events,
        })
    }

    /// A raiz do checkout da thread.
    pub fn root(&self) -> &Path {
        &self.session.root
    }

    /// Dispara o evento e manda cada aviso a quem acompanha o turno.
    pub async fn fire(&self, firing: &Firing, cancel: &CancellationToken) -> Outcome {
        let outcome = self
            .engine
            .fire(self.catalog.hooks(), &self.session, firing, cancel)
            .await;
        for notice in &outcome.notices {
            tracing::debug!(event = %notice.event, kind = ?notice.kind, "hook changed the turn");
            let _ = self.events.send(TurnEvent::Hook(notice.clone()));
        }
        outcome
    }
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
