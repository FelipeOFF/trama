//! O `ConfigChange` no turno de provider (I42 e I46 do grill do M4b).
//!
//! No começo de cada rodada, o turno relê as settings (H53), e cada arquivo de settings cuja versão
//! que vale é outra que a aceita pela thread ([`crate::thread_settings`]) dispara o `ConfigChange`,
//! com o `source` do Claude Code e o `file_path`. O `source` é `user_settings` no arquivo da instância, no `~/.claude/settings.json` e
//! no `mcpServers` do topo do `~/.claude.json`; `project_settings` no do workspace, no
//! `.claude/settings.json` e no `.mcp.json`; e `local_settings` no `.claude/settings.local.json` e
//! no escopo local do `~/.claude.json`, como os escopos do Claude Code. Dos arquivos do Claude Code
//! conta só a parte que o Trama lê. A mudança pode vir da `trama_settings`, de uma edição de
//! arquivo do agente ou da pessoa. Os hooks que decidem são os da versão de antes, para uma
//! mudança que desliga os hooks, ou que tira o hook que a barraria, não escapar dele. A mudança que
//! passa vira a versão aceita. Um bloqueio mantém a thread na versão aceita, com um aviso, até o
//! arquivo mudar de novo ou, num processo novo, até um hook deixar a mudança passar (I69).
//!
//! Uma mudança nos hooks, no `disableAllHooks` ou nos servidores de `mcp.servers` (o `mcpServers`,
//! nos arquivos do Claude Code) vira também um aviso, no transcript e para quem acompanha o turno,
//! com o valor novo de cada evento, da chave e de cada servidor, para a pessoa ver o comando que
//! vai rodar. O valor sai redigido como a `trama_settings` o mostra e sem os valores do cofre, e o
//! aviso diz se a mudança foi barrada.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Map, Value};
use trama_core::{
    ChangedSetting, ContentBlock, HookEvent, Role, SettingsChange, SettingsChangeScope,
};
use trama_extensions::ClaudeFile;
use trama_hooks::{Firing, Outcome};

use crate::hooks::{self, DISABLE_ALL_HOOKS_SETTING, HOOKS_SETTING, Hooks};
use crate::round::TurnContext;
use crate::settings::{Scope, Source};
use crate::thread_settings::{self, Changed};
use crate::tools::redacted;
use crate::turn_end::{self, declares};
use crate::{RuntimeError, Settings, TurnEvent};

/// Dispara o `ConfigChange` de cada arquivo que mudou e devolve as settings da rodada, com a
/// versão anterior dos arquivos cuja mudança um hook barrou.
pub async fn perceive(
    context: &TurnContext,
    mut settings: Settings,
    changed: Vec<Changed>,
) -> Result<Settings, RuntimeError> {
    let before = changed.iter().fold(settings.clone(), |before, change| {
        before.replacing(&change.source, &change.file, &change.previous)
    });
    let hooks = deciding(context, &before).await?;
    let mut passed = Vec::new();
    for change in changed {
        let outcome = match &hooks {
            Some(hooks) => hooks.fire(&firing(&change), &context.cancel).await,
            None => Outcome::default(),
        };
        let barred = outcome.refusal.is_some();
        if barred {
            tracing::warn!(file = %change.file.display(), "a ConfigChange hook barred a settings change; keeping the previous version");
            thread_settings::bar(&context.inner, context.turn.thread_id, &change).await?;
            settings = settings.replacing(&change.source, &change.file, &change.previous);
            context.notify(TurnEvent::SettingsRejected {
                problems: vec![format!(
                    "um hook ConfigChange barrou a mudança em {}",
                    change.file.display()
                )],
            });
        }
        let notice = notice(context, &change, barred);
        if let Some(notice) = &notice {
            context.notify(TurnEvent::SettingsChanged(notice.clone()));
        }
        let content: Vec<ContentBlock> = outcome
            .notices
            .into_iter()
            .map(ContentBlock::Hook)
            .chain(notice.map(ContentBlock::Settings))
            .collect();
        if !content.is_empty() {
            turn_end::append(context, Role::User, content).await?;
        }
        if !barred {
            passed.push((change.source, change.file, change.current));
        }
    }
    thread_settings::accept(&context.inner, context.turn.thread_id, passed).await?;
    Ok(settings)
}

/// Os hooks das settings de antes da mudança que decidem o `ConfigChange`, com os das skills
/// invocadas na thread e o MCP da thread, para um hook `mcp_tool`; `None` sem nenhum hook do
/// evento.
async fn deciding(context: &TurnContext, before: &Settings) -> Result<Option<Hooks>, RuntimeError> {
    let thread = context.turn.thread_id;
    let skills = context
        .inner
        .db
        .run(move |db| db.skill_invocations(thread))
        .await?;
    let mut list = hooks::list(before, context.inner.home.as_deref(), Some(&context.root));
    hooks::add_skills(&mut list, &skills, &context.root);
    if !declares(&list.catalog, HookEvent::ConfigChange) {
        return Ok(None);
    }
    let hooks = Hooks::new(
        &context.inner,
        Arc::new(list.catalog),
        thread,
        context.root.clone(),
        context.events.clone(),
        Arc::clone(&context.hook_warnings),
    );
    Ok(hooks.map(|hooks| hooks.with_mcp(context.mcp.clone())))
}

/// O aviso da mudança nos hooks, no `disableAllHooks` e nos servidores MCP do arquivo; `None`
/// quando nenhum deles mudou.
fn notice(context: &TurnContext, change: &Changed, barred: bool) -> Option<SettingsChange> {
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
    Some(context.inner.secrets.redactions().settings_change(notice))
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
            value: value.map(|value| redacted(&redact, value.clone())),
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
