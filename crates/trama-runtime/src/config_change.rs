//! O `ConfigChange` (I42, I46, I69 e I70 do grill do M4b).
//!
//! Sempre que o Trama vai carregar hooks, no começo de cada rodada (H53) e fora dela, como antes do
//! `UserPromptSubmit`, do `SessionEnd` e dos outros ([`crate::turn_end::thread_hooks`]), ele relê
//! as settings ([`check`]), e cada arquivo de settings cuja versão que vale é outra que a aceita
//! pela thread ([`crate::thread_settings`]) dispara o `ConfigChange`, com o `source` do Claude Code
//! e o `file_path`. O `source` é `user_settings` no arquivo da instância, no
//! `~/.claude/settings.json` e no `mcpServers` do topo do `~/.claude.json`; `project_settings` no
//! do workspace, no `.claude/settings.json` e no `.mcp.json`; e `local_settings` no
//! `.claude/settings.local.json` e no escopo local do `~/.claude.json`, como os escopos do Claude
//! Code. Dos arquivos do Claude Code conta só a parte que o Trama lê. A mudança pode vir da
//! `trama_settings`, de uma edição de arquivo do agente ou da pessoa. Os hooks que decidem são os
//! da versão de antes, para uma mudança que desliga os hooks, ou que tira o hook que a barraria,
//! não escapar dele. A mudança que passa vira a versão aceita e vale na hora, já para o hook que ia
//! carregar. Um bloqueio mantém a thread na versão aceita, com um aviso, até o arquivo mudar de
//! novo ou, num processo novo, até um hook deixar a mudança passar (I69). A conferência de uma
//! thread roda uma de cada vez no processo, para a mesma mudança não disparar duas vezes.
//!
//! Uma mudança nos hooks, no `disableAllHooks` ou nos servidores de `mcp.servers` (o `mcpServers`,
//! nos arquivos do Claude Code) vira também um aviso, no transcript e para quem acompanha, com o
//! valor novo de cada evento, da chave e de cada servidor, para a pessoa ver o comando que vai
//! rodar. O valor sai redigido como a `trama_settings` o mostra, menos os `args` de um servidor
//! MCP, que aparecem (I72); neles e no resto, os valores do cofre e as credenciais dos providers
//! que o ambiente dá viram `[redacted:NOME]`. O aviso diz se a mudança foi barrada. Na rodada, o
//! aviso fica no turno; fora dela, com o que quem carrega os hooks grava, como o prompt.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::mpsc;
use trama_core::{
    ChangedSetting, ContentBlock, HookEvent, SettingsChange, SettingsChangeScope, ThreadId,
};
use trama_extensions::{ClaudeFile, ClaudeFiles, Homes};
use trama_hooks::{Firing, Outcome};
use trama_llm::CancellationToken;

use crate::hook_mcp::HookMcp;
use crate::hooks::{self, DISABLE_ALL_HOOKS_SETTING, HOOKS_SETTING, Hooks, Warned};
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::settings::{Scope, Source};
use crate::thread_settings::{self, Changed};
use crate::tools::noticed;
use crate::turn_end::{self, declares};
use crate::{RuntimeError, Settings, TurnEvent, plugins};

/// Onde a conferência das settings roda: a thread, o checkout dela, quem acompanha, o cancelamento
/// dos hooks, os tipos de hook já avisados e o MCP que os hooks veem; sem ele, fora de uma rodada,
/// o MCP sobe só para um hook `mcp_tool`.
pub struct Check<'a> {
    pub inner: &'a Inner,
    pub thread: ThreadId,
    pub parent: Option<ThreadId>,
    pub root: &'a Path,
    pub events: &'a mpsc::UnboundedSender<TurnEvent>,
    pub cancel: &'a CancellationToken,
    pub warned: &'a Warned,
    pub mcp: Option<&'a HookMcp>,
}

impl<'a> Check<'a> {
    /// A conferência no começo de uma rodada do turno.
    pub fn round(context: &'a TurnContext) -> Self {
        Self {
            inner: &context.inner,
            thread: context.turn.thread_id,
            parent: context.subagents.parent(),
            root: &context.root,
            events: &context.events,
            cancel: &context.cancel,
            warned: &context.hook_warnings,
            mcp: Some(&context.mcp),
        }
    }

    /// Manda o evento a quem acompanha. Quem consome pode ter parado de ler.
    fn notify(&self, event: TurnEvent) {
        let _ = self.events.send(event);
    }
}

/// Confere as settings da thread antes de carregar hooks: fixa a versão dos arquivos do Claude
/// Code, compara cada arquivo com a versão aceita e dispara o `ConfigChange` dos que mudaram.
/// Devolve as settings que valem, com a versão aceita dos arquivos cuja mudança um hook barrou, e
/// o que vai para o transcript, uma lista por mudança.
pub async fn check(
    check: &Check<'_>,
    settings: Settings,
) -> Result<(Settings, Vec<Vec<ContentBlock>>), RuntimeError> {
    let (settings, claude) = pin_claude(check.inner, check.root, settings);
    let _turn = check.inner.checks.turn(check.thread).await;
    let (settings, changed) =
        thread_settings::perceive(check.inner, check.thread, settings, &claude).await?;
    if changed.is_empty() {
        return Ok((settings, Vec::new()));
    }
    decide(check, settings, changed).await
}

/// As settings com a versão dos arquivos do Claude Code do checkout fixada, e essa versão; nenhum
/// arquivo com as fontes do Claude Code desligadas.
fn pin_claude(inner: &Inner, root: &Path, settings: Settings) -> (Settings, ClaudeFiles) {
    if !plugins::claude_code_enabled(&settings) {
        return (settings, ClaudeFiles::default());
    }
    let homes = inner.home.as_deref().map(Homes::new);
    let files = settings.claude_files(homes.as_ref(), Some(root));
    (settings.pinning(files.clone()), files)
}

/// Dispara o `ConfigChange` de cada arquivo que mudou e devolve as settings que valem, com a
/// versão anterior dos arquivos cuja mudança um hook barrou, e o que vai para o transcript.
async fn decide(
    check: &Check<'_>,
    mut settings: Settings,
    changed: Vec<Changed>,
) -> Result<(Settings, Vec<Vec<ContentBlock>>), RuntimeError> {
    let before = changed.iter().fold(settings.clone(), |before, change| {
        before.replacing(&change.source, &change.file, &change.previous)
    });
    let hooks = deciding(check, &before).await?;
    let mut passed = Vec::new();
    let mut recorded = Vec::new();
    for change in changed {
        let outcome = match &hooks {
            Some(hooks) => hooks.fire(&firing(&change), check.cancel).await,
            None => Outcome::default(),
        };
        let barred = outcome.refusal.is_some();
        if barred {
            tracing::warn!(file = %change.file.display(), "a ConfigChange hook barred a settings change; keeping the previous version");
            thread_settings::bar(check.inner, check.thread, &change).await?;
            settings = settings.replacing(&change.source, &change.file, &change.previous);
            check.notify(TurnEvent::SettingsRejected {
                problems: vec![format!(
                    "um hook ConfigChange barrou a mudança em {}",
                    change.file.display()
                )],
            });
        }
        let notice = notice(check.inner, &change, barred);
        if let Some(notice) = &notice {
            check.notify(TurnEvent::SettingsChanged(notice.clone()));
        }
        let content: Vec<ContentBlock> = outcome
            .notices
            .into_iter()
            .map(ContentBlock::Hook)
            .chain(notice.map(ContentBlock::Settings))
            .collect();
        if !content.is_empty() {
            recorded.push(content);
        }
        if !barred {
            passed.push((change.source, change.file, change.current));
        }
    }
    thread_settings::accept(check.inner, check.thread, passed).await?;
    Ok((settings, recorded))
}

/// Os hooks das settings de antes da mudança que decidem o `ConfigChange`, com os das skills
/// invocadas na thread e o MCP da thread, para um hook `mcp_tool`; `None` sem nenhum hook do
/// evento.
async fn deciding(check: &Check<'_>, before: &Settings) -> Result<Option<Hooks>, RuntimeError> {
    let thread = check.thread;
    let skills = check
        .inner
        .db
        .run(move |db| db.skill_invocations(thread))
        .await?;
    let mut list = hooks::list(before, check.inner.home.as_deref(), Some(check.root));
    hooks::add_skills(&mut list, &skills, check.root);
    if !declares(&list.catalog, HookEvent::ConfigChange) {
        return Ok(None);
    }
    let mcp = match check.mcp {
        Some(mcp) => Some(mcp.clone()),
        None => turn_end::hook_mcp(check.inner, thread, check.root, &list.catalog, before).await,
    };
    let hooks = Hooks::new(
        check.inner,
        Arc::new(list.catalog),
        thread,
        check.root.to_path_buf(),
        check.events.clone(),
        Arc::clone(check.warned),
    )
    .map(|hooks| hooks.in_child_of(check.parent));
    Ok(match (hooks, mcp) {
        (Some(hooks), Some(mcp)) => Some(hooks.with_mcp(mcp)),
        (hooks, _) => hooks,
    })
}

/// O aviso da mudança nos hooks, no `disableAllHooks` e nos servidores MCP do arquivo; `None`
/// quando nenhum deles mudou.
fn notice(inner: &Inner, change: &Changed, barred: bool) -> Option<SettingsChange> {
    let mut keys = Vec::new();
    members(&mut keys, &[HOOKS_SETTING], &[], change);
    let flag = |values: &Map<String, Value>| values.get(DISABLE_ALL_HOOKS_SETTING).cloned();
    let disabled = flag(&change.current);
    if flag(&change.previous) != disabled {
        keys.push(ChangedSetting {
            key: DISABLE_ALL_HOOKS_SETTING.to_owned(),
            value: disabled,
        });
    }
    members(&mut keys, &["mcp", "servers"], &[], change);
    members(&mut keys, &[MCP_SERVERS], &["mcp", "servers"], change);
    if keys.is_empty() {
        return None;
    }
    let notice = SettingsChange {
        file: change.file.clone(),
        scope: scope(&change.source),
        keys,
        barred,
    };
    Some(inner.secrets.settings_change(notice))
}

/// O escopo do arquivo no aviso.
const fn scope(source: &Source) -> SettingsChangeScope {
    match source {
        Source::Trama(Scope::Instance) => SettingsChangeScope::Instance,
        Source::Trama(Scope::Workspace) => SettingsChangeScope::Workspace,
        Source::Claude(ClaudeFile::User(_) | ClaudeFile::McpUser(_)) => {
            SettingsChangeScope::ClaudeUser
        }
        Source::Claude(ClaudeFile::Project(_) | ClaudeFile::McpProject(_)) => {
            SettingsChangeScope::ClaudeProject
        }
        Source::Claude(ClaudeFile::Local(_) | ClaudeFile::McpLocal { .. }) => {
            SettingsChangeScope::ClaudeLocal
        }
    }
}

/// A chave dos servidores nos arquivos do Claude Code.
const MCP_SERVERS: &str = trama_extensions::mcp::MCP_SERVERS;

/// Acrescenta cada membro do objeto em `at` que mudou no arquivo, pelo nome, com o valor novo,
/// redigido como o valor de `redact_as` nas settings do Trama, quando ele não é vazio.
fn members(keys: &mut Vec<ChangedSetting>, at: &[&str], redact_as: &[&str], change: &Changed) {
    let empty = Map::new();
    let object = |values| object(values, at).unwrap_or(&empty);
    let (before, after) = (object(&change.previous), object(&change.current));
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for name in names {
        let value = after.get(name);
        if before.get(name) == value {
            continue;
        }
        let path = |at: &[&str]| -> Vec<String> {
            at.iter()
                .map(|part| (*part).to_owned())
                .chain(std::iter::once(name.clone()))
                .collect()
        };
        let redact = path(if redact_as.is_empty() { at } else { redact_as });
        keys.push(ChangedSetting {
            key: path(at).join("."),
            value: value.map(|value| noticed(&redact, value.clone())),
        });
    }
}

/// O objeto no caminho `at` das settings, se há um.
fn object<'a>(values: &'a Map<String, Value>, at: &[&str]) -> Option<&'a Map<String, Value>> {
    at.iter()
        .try_fold(values, |values, name| values.get(*name)?.as_object())
}

/// O disparo do `ConfigChange` de um arquivo, com o `source` no matcher.
fn firing(change: &Changed) -> Firing {
    let source = match scope(&change.source) {
        SettingsChangeScope::Instance | SettingsChangeScope::ClaudeUser => "user_settings",
        SettingsChangeScope::Workspace | SettingsChangeScope::ClaudeProject => "project_settings",
        SettingsChangeScope::ClaudeLocal => "local_settings",
    };
    let mut fields = Map::new();
    fields.insert("source".to_owned(), source.into());
    fields.insert(
        "file_path".to_owned(),
        change.file.display().to_string().into(),
    );
    Firing {
        event: HookEvent::ConfigChange,
        subject: Some(source.to_owned()),
        aliases: Vec::new(),
        fields,
    }
}
