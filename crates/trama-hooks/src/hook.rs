//! Os hooks declarados, no schema do Claude Code.
//!
//! Cada evento leva uma lista de grupos `{matcher, hooks}`, e cada hook do grupo tem o tipo do
//! handler e os campos dele, em camelCase.
//!
//! [`parse`] lê o bloco `hooks` de um arquivo e devolve cada hook com o evento e o matcher do
//! grupo. Um evento, um matcher ou um hook que não vale fica de fora com um problema, e o resto do
//! bloco vale.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use trama_core::HookEvent;

use crate::matcher::{Matcher, Syntax};

/// O tempo máximo padrão de um hook `command`, como no Claude Code.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// Um hook de um evento: o matcher do grupo dele, o handler e a chave que o identifica.
#[derive(Debug, Clone)]
pub struct Hook {
    /// O evento em que o hook roda.
    pub event: HookEvent,
    /// O que o grupo do hook casa.
    pub matcher: Matcher,
    /// O que o hook roda.
    pub handler: Handler,
    /// A chave do hook: dois hooks com a mesma chave são o mesmo hook e rodam uma vez num disparo.
    pub identity: Identity,
}

/// A chave com que o Claude Code reconhece o mesmo hook em duas fontes (I47 do grill do M4b).
///
/// Ela leva o tipo, o `if` e, no `command`, o `shell` (`bash` quando falta), o `command` e os
/// `args`; no `http`, a `url`; no `mcp_tool`, o `server`, a `tool` e o `input`; no `prompt` e no
/// `agent`, o `prompt`. O matcher, o `timeout` e os outros campos ficam de fora.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Identity(String);

impl Identity {
    /// A chave de um handler como está no arquivo.
    fn of(handler: &Value) -> Self {
        let text = |name: &str| {
            handler
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let json = |name: &str, absent: &str| {
            handler
                .get(name)
                .filter(|value| !value.is_null())
                .map_or_else(|| absent.to_owned(), Value::to_string)
        };
        let kind = text("type");
        let mut parts = match kind.as_str() {
            "command" => vec![
                handler
                    .get("shell")
                    .and_then(Value::as_str)
                    .unwrap_or(DEFAULT_SHELL)
                    .to_owned(),
                text("command"),
                json("args", "null"),
            ],
            "http" => vec![text("url")],
            "mcp_tool" => vec![text("server"), text("tool"), json("input", "{}")],
            _ => vec![text("prompt")],
        };
        parts.insert(0, kind);
        parts.push(text("if"));
        Self(parts.join("\0"))
    }
}

/// O shell da forma shell quando o hook não diz qual.
const DEFAULT_SHELL: &str = "bash";

/// O que um hook roda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handler {
    /// Um comando, na forma shell ou na forma exec.
    Command(Command),
    /// Um tipo que o motor aceita e não roda, com o nome dele: `http`, `mcp_tool`, `prompt` ou
    /// `agent`.
    NotRun(String),
}

/// Um hook `command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// O comando de shell, rodado com `bash -c`, ou, com `args`, o executável.
    pub command: String,
    /// Os argumentos da forma exec, que roda o executável sem shell.
    pub args: Option<Vec<String>>,
    /// O tempo máximo, quando o hook declara um.
    pub timeout: Option<Duration>,
}

impl Command {
    /// O tempo máximo do hook: o declarado ou [`COMMAND_TIMEOUT`].
    pub fn timeout(&self) -> Duration {
        self.timeout.unwrap_or(COMMAND_TIMEOUT)
    }
}

impl Handler {
    /// O hook como a pessoa o declarou, para os avisos: o comando seguido dos argumentos, ou o
    /// tipo de um handler que não roda.
    pub fn label(&self) -> String {
        match self {
            Self::Command(Command {
                command,
                args: Some(args),
                ..
            }) => std::iter::once(command.as_str())
                .chain(args.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" "),
            Self::Command(command) => command.command.clone(),
            Self::NotRun(kind) => kind.clone(),
        }
    }
}

/// Os hooks de um bloco `hooks`, na ordem em que aparecem, e os problemas do que ficou de fora.
#[derive(Debug, Default)]
pub struct Parsed {
    pub hooks: Vec<Hook>,
    pub problems: Vec<Problem>,
}

/// Uma parte do bloco `hooks` que não vale e ficou de fora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Onde a parte está, como `hooks.PreToolUse[0].hooks[1]`.
    pub at: String,
    /// Por que ela não vale.
    pub message: String,
}

impl Problem {
    fn new(at: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            at: at.into(),
            message: message.into(),
        }
    }
}

/// Os hooks do valor da chave `hooks` de um arquivo.
pub fn parse(value: &Value) -> Parsed {
    let mut parsed = Parsed::default();
    let Some(events) = value.as_object() else {
        parsed.problems.push(Problem::new(
            "hooks",
            "precisa ser um objeto com os eventos",
        ));
        return parsed;
    };
    for (name, groups) in events {
        let at = format!("hooks.{name}");
        match name.parse::<HookEvent>() {
            Ok(event) => event_groups(event, groups, &at, &mut parsed),
            Err(_) => parsed
                .problems
                .push(Problem::new(at, "o evento não existe no Claude Code")),
        }
    }
    parsed
}

fn event_groups(event: HookEvent, groups: &Value, at: &str, parsed: &mut Parsed) {
    let Some(groups) = groups.as_array() else {
        parsed
            .problems
            .push(Problem::new(at, "precisa ser uma lista de grupos"));
        return;
    };
    for (index, group) in groups.iter().enumerate() {
        let at = format!("{at}[{index}]");
        match serde_json::from_value::<Group>(group.clone()) {
            Ok(read) => group_hooks(event, read, group, &at, parsed),
            Err(error) => parsed.problems.push(Problem::new(at, error.to_string())),
        }
    }
}

/// Os hooks de um grupo lido, com a chave de cada um tirada do grupo como está no arquivo.
fn group_hooks(event: HookEvent, group: Group, raw: &Value, at: &str, parsed: &mut Parsed) {
    let matcher = match Matcher::parse(group.matcher.as_deref(), syntax(event)) {
        Ok(matcher) => matcher,
        // O grupo inteiro fica de fora, então o problema aponta o grupo.
        Err(error) => {
            parsed.problems.push(Problem::new(at, error.to_string()));
            return;
        }
    };
    let raw = raw.get("hooks").and_then(Value::as_array);
    for (index, handler) in group.hooks.into_iter().enumerate() {
        let identity = Identity::of(raw.and_then(|raw| raw.get(index)).unwrap_or(&Value::Null));
        match handler.into_handler() {
            Ok(handler) => parsed.hooks.push(Hook {
                event,
                matcher: matcher.clone(),
                handler,
                identity,
            }),
            Err(problem) => parsed
                .problems
                .push(Problem::new(format!("{at}.hooks[{index}]"), problem)),
        }
    }
}

/// A sintaxe do matcher no evento: o `FileChanged` e o `StopFailure` só aceitam nomes com letras,
/// dígitos, `_` e `|`.
const fn syntax(event: HookEvent) -> Syntax {
    match event {
        HookEvent::FileChanged | HookEvent::StopFailure => Syntax::Narrow,
        _ => Syntax::Standard,
    }
}

#[derive(Debug, Deserialize)]
struct Group {
    #[serde(default)]
    matcher: Option<String>,
    #[serde(default)]
    hooks: Vec<RawHandler>,
}

/// Um handler como está no arquivo. Os campos que o motor não usa ficam de fora da leitura.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHandler {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    timeout: Option<f64>,
}

impl RawHandler {
    fn into_handler(self) -> Result<Handler, String> {
        match self.kind.as_str() {
            "command" => {
                let command = self
                    .command
                    .filter(|command| !command.trim().is_empty())
                    .ok_or("o hook `command` precisa de `command`")?;
                let timeout = self
                    .timeout
                    .map(Duration::try_from_secs_f64)
                    .transpose()
                    .map_err(|_| "o `timeout` precisa ser um número de segundos ≥ 0")?;
                Ok(Handler::Command(Command {
                    command,
                    args: self.args,
                    timeout,
                }))
            }
            "http" | "mcp_tool" | "prompt" | "agent" => Ok(Handler::NotRun(self.kind)),
            other => Err(format!("o tipo `{other}` não existe no Claude Code")),
        }
    }
}
