//! Os hooks no turno de provider (I02, I05, I09, I17, I19 do grill do M4b).
//!
//! O runtime monta um [`Engine`] por processo: os hooks começam com o ambiente do processo, sem as
//! variáveis que guardam credenciais de provider, e os valores dessas variáveis somem dos textos
//! que um hook devolve. Cada rodada relê os hooks das settings (H53): o bloco `hooks` de cada
//! arquivo, da instância e do workspace, somados, ou nenhum com `disableAllHooks`.
//!
//! Os hooks do frontmatter das skills invocadas na thread entram depois dos das settings, com o
//! bloco gravado na invocação, e valem até o fim da thread (I13). Invocar a skill de novo registra
//! os hooks dela de novo, no lugar dos anteriores. Um hook `once` de skill que roda bem sai: o
//! disparo grava a saída no banco, e nem este processo nem outro o rodam de novo.
//!
//! [`Hooks::fire`] dispara um evento na thread do turno, e cada aviso do disparo sai para quem
//! acompanha o turno em [`TurnEvent::Hook`] assim que o hook termina, também sem os valores do
//! cofre com a redação ligada (I51). Quem dispara guarda os avisos no transcript, junto do que o
//! evento mudou. Os hooks em segundo plano deixam o que respondem no motor, e [`deliver_later`]
//! grava isso antes do request da rodada seguinte, na mesma thread.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;
use trama_core::{ContentBlock, HookEvent, HookNoticeKind, Role, ThreadId};
use trama_db::SkillInvocation;
use trama_extensions::{HookCatalog, HookOrigin, SourcedHook};
use trama_hooks::{Engine, Firing, Handler, Outcome, Session};
use trama_llm::{CancellationToken, credentials};

use crate::bridge::Bridge;
use crate::options::EnvLookup;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::secrets::Secrets;
use crate::{RuntimeError, Settings, SettingsError, SettingsScope, TurnEvent};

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

/// Os hooks das settings, o bloco `hooks` de cada arquivo, do que vale menos para o que vale mais,
/// e depois os das skills invocadas na thread, menos os `once` que já saíram, somados, com os
/// problemas dos que ficaram de fora. Com `disableAllHooks`, nenhum.
pub fn catalog(settings: &Settings, skills: &[SkillInvocation]) -> (HookCatalog, Vec<String>) {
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
    for invocation in latest(skills) {
        if let Some(hooks) = &invocation.hooks {
            let origin = HookOrigin::Skill {
                file: invocation.path.clone(),
                invocation: invocation.id,
            };
            let added = catalog.add_except(&origin, hooks, &invocation.spent);
            problems.extend(added.iter().map(ToString::to_string));
        }
    }
    (catalog, problems)
}

/// A última invocação de cada skill, na ordem em que a skill foi invocada pela primeira vez.
fn latest(skills: &[SkillInvocation]) -> Vec<&SkillInvocation> {
    let mut latest: Vec<&SkillInvocation> = Vec::new();
    for invocation in skills {
        match latest.iter_mut().find(|seen| seen.name == invocation.name) {
            Some(seen) => *seen = invocation,
            None => latest.push(invocation),
        }
    }
    latest
}

/// Os tipos de handler sem suporte já avisados num turno: cada um avisa uma vez por turno.
pub type Warned = Arc<Mutex<HashSet<String>>>;

/// O que a conferência das settings acha nos hooks de cada arquivo, valendo ou não o
/// `disableAllHooks`: os hooks que não valem, como erro com o lugar e o arquivo, e os de um tipo
/// que o Trama aceita e ainda não roda, como aviso.
pub fn check(settings: &Settings) -> (Vec<SettingsError>, Vec<String>) {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    for (_, file, hooks) in settings.each_file(HOOKS_SETTING) {
        let parsed = trama_hooks::parse(hooks);
        problems.extend(
            parsed
                .problems
                .into_iter()
                .map(|problem| SettingsError::invalid(&problem.at, Some(file), problem.message)),
        );
        for hook in &parsed.hooks {
            if let Handler::NotRun(kind) = &hook.handler {
                let warning = format!(
                    "o hook `{kind}` do {} em {} é aceito e ainda não roda no Trama",
                    hook.event,
                    file.display()
                );
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        }
    }
    (problems, warnings)
}

/// Os hooks de um turno numa thread: o motor do processo, os hooks que valem na rodada, para
/// onde vão os avisos, o que o turno já avisou e os hooks `once` que saíram.
#[derive(Debug, Clone)]
pub struct Hooks {
    engine: Arc<Engine>,
    catalog: Arc<HookCatalog>,
    session: Session,
    events: mpsc::UnboundedSender<TurnEvent>,
    warned: Warned,
    /// O cofre, cujos valores com a redação ligada saem dos avisos.
    secrets: Secrets,
    /// O banco, onde um hook `once` grava que saiu.
    db: Bridge,
    thread: ThreadId,
    /// Os hooks `once` que saíram desde que o catálogo foi lido, pela invocação e pela posição.
    spent: Arc<Mutex<HashSet<(i64, usize)>>>,
}

impl Hooks {
    /// Os hooks do turno na sessão da thread `thread`, cujo checkout está em `root`, com o motor
    /// do processo, ou `None` sem nenhum hook. O `statusMessage` de um hook que começa sai em
    /// [`TurnEvent::Hook`], os tipos sem suporte avisam uma vez em `warned`, que o turno inteiro
    /// divide, e os avisos saem sem os valores do cofre com a redação ligada.
    pub fn new(
        inner: &Inner,
        catalog: Arc<HookCatalog>,
        thread: ThreadId,
        root: PathBuf,
        events: mpsc::UnboundedSender<TurnEvent>,
        warned: Warned,
    ) -> Option<Self> {
        (!catalog.is_empty()).then(|| {
            let status = events.clone();
            let vault = inner.secrets.clone();
            let session = Session {
                status: Some(Arc::new(move |notice| {
                    let notice = vault.redactions().hook_notice(notice);
                    let _ = status.send(TurnEvent::Hook(notice));
                })),
                ..session(inner, thread, root)
            };
            Self {
                engine: Arc::clone(&inner.hooks),
                catalog,
                session,
                events,
                warned,
                secrets: inner.secrets.clone(),
                db: inner.db.clone(),
                thread,
                spent: Arc::default(),
            }
        })
    }

    /// A raiz do checkout da thread.
    pub fn root(&self) -> &Path {
        &self.session.root
    }

    /// Dispara o evento e manda cada aviso a quem acompanha o turno. Um hook de um tipo que o
    /// Trama ainda não roda avisa uma vez por turno.
    pub async fn fire(&self, firing: &Firing, cancel: &CancellationToken) -> Outcome {
        let live: Vec<&SourcedHook> = {
            let spent = self.spent.lock().unwrap_or_else(PoisonError::into_inner);
            self.catalog
                .sourced()
                .iter()
                .filter(|sourced| once(sourced).is_none_or(|key| !spent.contains(&key)))
                .collect()
        };
        let tracked = self
            .engine
            .fire_tracked(
                live.iter().map(|sourced| &sourced.hook),
                &self.session,
                firing,
                cancel,
            )
            .await;
        self.spend(&live, &tracked.succeeded).await;
        let mut outcome = tracked.outcome;
        outcome.notices.retain(|notice| {
            notice.kind != HookNoticeKind::Skipped
                || self
                    .warned
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(notice.text.clone())
        });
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

impl Hooks {
    /// Grava que saíram os hooks `once` de skill que rodaram bem, cada um uma vez, mesmo com
    /// chamadas em paralelo.
    async fn spend(&self, live: &[&SourcedHook], succeeded: &[usize]) {
        let keys = succeeded
            .iter()
            .filter_map(|&position| live.get(position))
            .filter_map(|sourced| once(sourced));
        for key in keys {
            if !self
                .spent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key)
            {
                continue;
            }
            let (invocation, position) = key;
            let spent = self
                .db
                .write(self.thread, move |db, version| {
                    db.spend_skill_hook(invocation, position, version)
                })
                .await;
            if let Err(error) = spent {
                tracing::warn!(%error, "could not record that a once hook left");
            }
        }
    }
}

/// A invocação e a posição de um hook `once` de skill, o que ele grava ao sair; `None` nos outros
/// hooks, em que o `once` não vale.
const fn once(sourced: &SourcedHook) -> Option<(i64, usize)> {
    match &sourced.origin {
        HookOrigin::Skill { invocation, .. } if sourced.hook.once => {
            Some((*invocation, sourced.position))
        }
        _ => None,
    }
}

/// A sessão dos hooks de uma thread: o id dela, o checkout e a pasta dos arquivos dela na
/// instância (I08), onde ficam os textos de hook acima do limite.
pub fn session(inner: &Inner, thread: ThreadId, root: PathBuf) -> Session {
    Session {
        outputs: Some(inner.instance.thread_files(thread)),
        ..Session::new(thread.to_string(), root)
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

/// Grava, antes do request da rodada, o que os hooks em segundo plano da thread deixaram desde a
/// última vez: os contextos numa mensagem `user` que o modelo lê, com os avisos deles, e os avisos
/// em [`TurnEvent::Hook`], sem os valores do cofre com a redação ligada. Sem contexto, os avisos só
/// saem em eventos.
pub async fn deliver_later(context: &TurnContext) -> Result<(), RuntimeError> {
    let mut later = context
        .inner
        .hooks
        .take_later(&context.turn.thread_id.to_string());
    let redactions = context.inner.secrets.redactions();
    later.notices = std::mem::take(&mut later.notices)
        .into_iter()
        .map(|notice| redactions.hook_notice(notice))
        .collect();
    for notice in &later.notices {
        context.notify(TurnEvent::Hook(notice.clone()));
    }
    if later.context.is_empty() {
        return Ok(());
    }
    let text = later
        .context
        .iter()
        .map(|(event, text)| reminder(*event, text))
        .collect::<Vec<_>>()
        .join("\n");
    let content: Vec<ContentBlock> = std::iter::once(ContentBlock::Text { text })
        .chain(later.notices.into_iter().map(ContentBlock::Hook))
        .collect();
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    context
        .inner
        .db
        .write(thread, move |db, version| {
            db.append_message(turn, Role::User, content.clone(), version)
        })
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
