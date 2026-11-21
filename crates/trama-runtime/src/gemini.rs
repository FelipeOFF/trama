//! O Gemini CLI sob o Trama (I49, I61, I62): os hooks do conjunto do Trama traduzidos para os
//! eventos dele, no arquivo de settings de sistema que ele lê ao subir e a cada sessão, e o que ele
//! já carrega sozinho.
//!
//! - **Eventos:** no modo ACP, o Gemini CLI só dispara os eventos de modelo, sem equivalente no
//!   Claude Code, e o `SessionEnd`, quando o processo sai (spike #78). Só os hooks do `SessionEnd`
//!   vão; os dos outros eventos ficam de fora, com um aviso.
//! - **Handlers:** só o `command` na forma shell, que o Gemini CLI roda pelo shell. As variáveis de
//!   um hook de plugin vão exportadas antes do comando, e o `timeout` vai em milissegundos.
//! - **Hook repetido:** o Gemini CLI reconhece o mesmo hook pela chave `nome:comando`. Um hook com
//!   o comando de um que as settings dele já têm no mesmo evento vai com o nome daquele, e roda uma
//!   vez.
//! - **Settings de sistema:** o arquivo do Trama toma o lugar do de sistema do Gemini CLI, então
//!   leva o que aquele tinha, com os hooks do Trama depois dos dele.

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Map, Value, json};
use trama_acp::GeminiOverlay;
use trama_core::HookEvent;
use trama_db::SkillInvocation;
use trama_extensions::HookCatalog;
use trama_hooks::{Command, Handler, Hook, Matcher, Shell};

use crate::agent_overlay::AgentServers;
use crate::{Settings, hooks};

/// Os eventos do Gemini CLI que têm equivalente no Claude Code e disparam no modo ACP (I61).
const FIRES_IN_ACP: [&str; 1] = ["SessionEnd"];

/// O arquivo de settings da pessoa e o do workspace, a partir do HOME e da raiz do checkout.
const SETTINGS_FILE: &str = ".gemini/settings.json";

/// O que o Gemini CLI recebe do Trama numa sessão, e o que ficou de fora.
#[derive(Debug, Default)]
pub struct Translated {
    pub overlay: GeminiOverlay,
    /// Os hooks que ficaram de fora, para o aviso do turno.
    pub left_out: Vec<String>,
    /// Os servidores MCP que o Gemini CLI conecta sozinho.
    pub servers: AgentServers,
}

/// O arquivo de settings de sistema do Gemini CLI para uma sessão num checkout em `root`: o de
/// sistema que ele leria, em `system`, com os hooks do conjunto do Trama, os das skills invocadas
/// na thread inclusive.
pub fn translate(
    settings: &Settings,
    (home, root): (Option<&Path>, &Path),
    system: &Path,
    skills: &[SkillInvocation],
) -> Translated {
    let mut list = hooks::list(settings, home, Some(root));
    hooks::add_skills(&mut list, skills, root);
    hooks::plugin_data(&list.catalog);
    let files: Vec<Map<String, Value>> = std::iter::once(system.to_path_buf())
        .chain(home.map(|home| home.join(SETTINGS_FILE)))
        .chain(std::iter::once(root.join(SETTINGS_FILE)))
        .map(|file| object(&file))
        .collect();
    let own: Vec<OwnHook> = files.iter().flat_map(own_hooks).collect();
    let mut servers = AgentServers::default();
    for file in &files {
        servers.add(file);
    }
    let (groups, mut left_out) = groups(&list.catalog, &own);
    left_out.splice(0..0, list.problems);
    let mut overlay = GeminiOverlay {
        settings: files.into_iter().next().unwrap_or_default(),
    };
    merge(&mut overlay.settings, groups);
    Translated {
        overlay,
        left_out,
        servers,
    }
}

/// O objeto JSON do arquivo; vazio quando ele não existe ou não é um objeto.
pub fn object(file: &Path) -> Map<String, Value> {
    std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Um hook das settings do Gemini CLI: o evento, o comando e o nome.
struct OwnHook {
    event: String,
    command: String,
    name: Option<String>,
}

fn own_hooks(file: &Map<String, Value>) -> Vec<OwnHook> {
    let mut own = Vec::new();
    let events = file.get("hooks").and_then(Value::as_object).into_iter();
    for (event, groups) in events.flatten() {
        let handlers = groups
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|group| group.get("hooks")?.as_array())
            .flatten();
        own.extend(handlers.filter_map(|handler| {
            Some(OwnHook {
                event: event.clone(),
                command: handler.get("command")?.as_str()?.to_owned(),
                name: handler
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        }));
    }
    own
}

/// Os grupos do Gemini CLI com os hooks do catálogo, cada um uma vez, e os avisos do que ficou de
/// fora.
fn groups(catalog: &HookCatalog, own: &[OwnHook]) -> (Vec<(&'static str, Value)>, Vec<String>) {
    let mut groups = Vec::new();
    let mut left_out: Vec<String> = Vec::new();
    for (index, sourced) in catalog.sourced().iter().enumerate() {
        if catalog.original(index).is_some() {
            continue;
        }
        match group(&sourced.hook, own) {
            Ok(Some(group)) => groups.push(group),
            Err(warning) if !left_out.contains(&warning) => left_out.push(warning),
            Ok(None) | Err(_) => {}
        }
    }
    (groups, left_out)
}

/// O grupo do Gemini CLI com o hook, o aviso de por que ele fica de fora, ou nada, num hook que não
/// rodaria nem no Trama.
fn group(hook: &Hook, own: &[OwnHook]) -> Result<Option<(&'static str, Value)>, String> {
    let event = hook.event;
    let Some(target) = equivalent(event) else {
        return Err(format!(
            "os hooks do {event} ficam fora do Gemini CLI, que não tem um evento equivalente"
        ));
    };
    if !FIRES_IN_ACP.contains(&target) {
        return Err(format!(
            "os hooks do {event} ficam fora do Gemini CLI: o {target} dele não dispara no modo ACP"
        ));
    }
    // Fora dos eventos de tool, um hook com `if` não roda.
    if hook.condition.is_some() {
        return Ok(None);
    }
    let command = match &hook.handler {
        Handler::Command(Command {
            command,
            args: None,
            shell: Shell::Bash,
            ..
        }) => exported(&hook.environment, command),
        Handler::Command(_) => {
            return Err(format!(
                "o hook `{}` do {event} fica fora do Gemini CLI, que só roda o `command` na forma \
                 shell, pelo bash",
                hook.handler.label()
            ));
        }
        other => {
            return Err(format!(
                "o hook `{}` do {event} fica fora do Gemini CLI, que só roda hooks `command`",
                other.kind()
            ));
        }
    };
    let mut handler = json!({"type": "command", "command": command});
    let name = own
        .iter()
        .find(|known| known.event == target && known.command == command)
        .and_then(|known| known.name.as_deref());
    if let Some(name) = name {
        handler["name"] = json!(name);
    }
    if let Some(timeout) = hook.timeout {
        handler["timeout"] = json!(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX));
    }
    let mut group = json!({"hooks": [handler]});
    if !matches!(hook.matcher, Matcher::All) {
        group["matcher"] = json!(hook.matcher.to_string());
    }
    Ok(Some((target, group)))
}

/// O evento do Gemini CLI equivalente a um do Claude Code.
const fn equivalent(event: HookEvent) -> Option<&'static str> {
    Some(match event {
        HookEvent::PreToolUse => "BeforeTool",
        HookEvent::PostToolUse => "AfterTool",
        HookEvent::UserPromptSubmit => "BeforeAgent",
        HookEvent::Stop => "AfterAgent",
        HookEvent::SessionStart => "SessionStart",
        HookEvent::SessionEnd => "SessionEnd",
        HookEvent::PreCompact => "PreCompress",
        HookEvent::Notification => "Notification",
        _ => return None,
    })
}

/// O comando com as variáveis do hook exportadas antes dele, como as de um plugin.
fn exported(environment: &[(OsString, OsString)], command: &str) -> String {
    if environment.is_empty() {
        return command.to_owned();
    }
    let pairs: Vec<String> = environment
        .iter()
        .map(|(name, value)| {
            let value = value.to_string_lossy().replace('\'', r"'\''");
            format!("{}='{value}'", name.to_string_lossy())
        })
        .collect();
    format!("export {}; {command}", pairs.join(" "))
}

/// Acrescenta os grupos aos hooks das settings, depois dos que elas já têm em cada evento.
fn merge(settings: &mut Map<String, Value>, groups: Vec<(&'static str, Value)>) {
    if groups.is_empty() {
        return;
    }
    let mut hooks = match settings.remove("hooks") {
        Some(Value::Object(hooks)) => hooks,
        _ => Map::new(),
    };
    for (event, group) in groups {
        let entry = hooks
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(list) = entry {
            list.push(group);
        } else {
            *entry = Value::Array(vec![group]);
        }
    }
    settings.insert("hooks".to_owned(), Value::Object(hooks));
}
