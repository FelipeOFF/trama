//! Os hooks declarados, no schema do Claude Code.
//!
//! Cada evento leva uma lista de grupos `{matcher, hooks}`, e cada hook do grupo tem o tipo do
//! handler, os campos comuns (`if`, `timeout`, `statusMessage`, `once`) e os campos do tipo, em
//! camelCase.
//!
//! [`parse`] lê o bloco `hooks` de um arquivo e devolve cada hook com o evento e o matcher do
//! grupo. Um evento, um matcher ou um hook que não vale fica de fora com um problema, e o resto do
//! bloco vale. Num evento sem matcher, o matcher do grupo é ignorado, como no Claude Code.

use std::ffi::OsString;
use std::time::Duration;

use reqwest::Url;
use reqwest::header::HeaderName;
use serde::Deserialize;
use serde_json::{Map, Value};
use trama_core::HookEvent;

use crate::matcher::{Matcher, Syntax};
use crate::rule::Rule;

/// O tempo máximo padrão de um hook `command`, `http` ou `mcp_tool`, como no Claude Code.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// O tempo máximo padrão de um `command`, `http` ou `mcp_tool` no `UserPromptSubmit`, no
/// `PreModelSwitch` e no `PostModelSwitch`, e de um hook `prompt`.
pub const SHORT_TIMEOUT: Duration = Duration::from_secs(30);

/// O tempo máximo padrão de um `command`, `http` ou `mcp_tool` no `MessageDisplay`.
pub const DISPLAY_TIMEOUT: Duration = Duration::from_secs(10);

/// O tempo máximo padrão de um hook `agent`.
pub const AGENT_TIMEOUT: Duration = Duration::from_secs(60);

/// O orçamento padrão dos hooks do `SessionEnd`, todos juntos.
pub const SESSION_END_BUDGET: Duration = Duration::from_millis(1500);

/// O maior orçamento do `SessionEnd`, quando um hook declara um `timeout` maior.
pub const SESSION_END_MAX: Duration = Duration::from_secs(60);

/// Um hook de um evento: o matcher do grupo dele, o handler, os campos comuns e a chave que o
/// identifica.
#[derive(Debug, Clone)]
pub struct Hook {
    /// O evento em que o hook roda.
    pub event: HookEvent,
    /// O que o grupo do hook casa.
    pub matcher: Matcher,
    /// O que o hook roda.
    pub handler: Handler,
    /// O `if`: a regra de permissão que a chamada de tool precisa casar para o hook rodar.
    pub condition: Option<Rule>,
    /// O tempo máximo, quando o hook declara um.
    pub timeout: Option<Duration>,
    /// O texto mostrado enquanto o hook roda.
    pub status_message: Option<String>,
    /// O que uma falha do hook faz.
    pub on_failure: OnFailure,
    /// Se o hook sai depois da primeira execução bem-sucedida; só vale no frontmatter de skill.
    pub once: bool,
    /// A chave do hook: dois hooks com a mesma chave são o mesmo hook e rodam uma vez num disparo.
    pub identity: Identity,
    /// As variáveis que o hook ganha por cima das da sessão, como as do plugin de onde ele vem.
    /// Um hook lido de um bloco `hooks` não tem nenhuma; quem o soma às fontes as põe.
    pub environment: Vec<(OsString, OsString)>,
    /// De onde vem a fonte do hook: de uma que chega com o checkout, como o `.trama/` e o
    /// `.claude/` dele, um segredo do cofre só expande nos headers liberado para o workspace
    /// (I55). Um hook lido de um bloco `hooks` é pessoal; quem o soma às fontes diz de onde ele
    /// vem.
    pub provenance: Provenance,
}

/// De onde vem a fonte de um hook ou de um servidor MCP, o que decide os segredos do cofre que os
/// `${NOME}` dela recebem (I55).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Provenance {
    /// Uma fonte da pessoa, como as settings da instância, os arquivos do Claude Code no HOME, os
    /// plugins que ela instalou e as skills pessoais.
    #[default]
    Personal,
    /// Uma fonte que chega com o checkout, como o `.trama/settings.json` do workspace, o
    /// `.claude/` e o `.mcp.json` do checkout e as skills do projeto.
    Checkout,
}

/// O que uma falha do hook (não começar, outro código, fim do prazo, saída inválida) faz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnFailure {
    /// Deixa a ação seguir.
    #[default]
    Continue,
    /// Vale como o exit 2 do evento.
    Block,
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
    /// Um POST com a entrada em JSON.
    Http(Http),
    /// A chamada de uma tool de um servidor MCP.
    McpTool(McpTool),
    /// Um pedido a um modelo, que responde com a decisão.
    Prompt(Prompt),
    /// Um tipo que o motor aceita e não roda, com o nome dele: o `agent`.
    NotRun(String),
}

/// Um hook `prompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// O texto que vai ao modelo, com o `$ARGUMENTS` ainda por trocar.
    pub prompt: String,
    /// O modelo do hook, como está no arquivo; sem ele, o runtime escolhe.
    pub model: Option<String>,
    /// Se um `ok: false` devolve o motivo ao modelo e segue, nos eventos em que isso vale, em vez
    /// de encerrar o turno (`continueOnBlock`).
    pub continue_on_block: bool,
}

/// Um hook `mcp_tool`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    /// O servidor, pelo nome com que ele foi declarado.
    pub server: String,
    /// A tool, pelo nome no servidor.
    pub tool: String,
    /// Os argumentos, com os `${caminho}` ainda por trocar.
    pub input: Map<String, Value>,
}

/// Um hook `http`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Http {
    /// Para onde vai o POST com a entrada.
    pub url: String,
    /// Os headers do request, na ordem do arquivo, com as variáveis ainda por expandir.
    pub headers: Vec<(String, String)>,
    /// As variáveis que os valores dos headers podem expandir (`allowedEnvVars`).
    pub allowed_env_vars: Vec<String>,
}

/// Um hook `command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// O comando de shell, ou, com `args`, o executável.
    pub command: String,
    /// Os argumentos da forma exec, que roda o executável sem shell.
    pub args: Option<Vec<String>>,
    /// O shell da forma shell.
    pub shell: Shell,
    /// Se o hook roda em segundo plano.
    pub run: Run,
}

/// O shell da forma shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shell {
    /// `bash -c`, o padrão.
    #[default]
    Bash,
    /// `pwsh -Command`.
    PowerShell,
}

/// Como o evento espera um hook `command`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Run {
    /// O evento espera o hook e lê a resposta dele.
    #[default]
    Wait,
    /// Em segundo plano, sem prazo e sem decidir nada (`async`): o contexto chega depois.
    Background,
    /// Em segundo plano, com prazo, e o exit 2 acorda o modelo (`asyncRewake`).
    Rewake,
}

impl Handler {
    /// O tipo do handler, como no Claude Code.
    pub fn kind(&self) -> &str {
        match self {
            Self::Command(_) => "command",
            Self::Http(_) => "http",
            Self::McpTool(_) => "mcp_tool",
            Self::Prompt(_) => "prompt",
            Self::NotRun(kind) => kind,
        }
    }

    /// O hook como a pessoa o declarou, para os avisos: o comando seguido dos argumentos, a URL
    /// de um `http`, o servidor e a tool de um `mcp_tool` (`servidor/tool`), o começo do texto de
    /// um `prompt` ou o tipo de um handler que não roda.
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
            Self::Http(http) => http.url.clone(),
            Self::McpTool(call) => format!("{}/{}", call.server, call.tool),
            Self::Prompt(prompt) => opening(&prompt.prompt),
            Self::NotRun(kind) => kind.clone(),
        }
    }
}

/// Quantos caracteres do texto de um hook `prompt` aparecem nos avisos.
const PROMPT_LABEL: usize = 60;

/// A primeira linha do texto, cortada em [`PROMPT_LABEL`] caracteres.
fn opening(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    if line.chars().count() <= PROMPT_LABEL {
        return line.to_owned();
    }
    let cut: String = line.chars().take(PROMPT_LABEL).collect();
    format!("{}…", cut.trim_end())
}

impl Hook {
    /// Se o hook roda em segundo plano, sem o evento esperar por ele.
    pub fn in_background(&self) -> bool {
        matches!(&self.handler, Handler::Command(command) if command.run != Run::Wait)
    }

    /// O tempo máximo do hook: o declarado ou o padrão do Claude Code para o tipo e o evento.
    /// `None` num hook `async`, que roda sem prazo.
    pub fn timeout(&self) -> Option<Duration> {
        if matches!(&self.handler, Handler::Command(command) if command.run == Run::Background) {
            return None;
        }
        Some(self.timeout.unwrap_or_else(|| self.default_timeout()))
    }

    fn default_timeout(&self) -> Duration {
        match self.handler.kind() {
            "prompt" => SHORT_TIMEOUT,
            "agent" => AGENT_TIMEOUT,
            _ => match self.event {
                HookEvent::UserPromptSubmit
                | HookEvent::PreModelSwitch
                | HookEvent::PostModelSwitch => SHORT_TIMEOUT,
                HookEvent::MessageDisplay => DISPLAY_TIMEOUT,
                HookEvent::SessionEnd => SESSION_END_BUDGET,
                _ => COMMAND_TIMEOUT,
            },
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
    let pattern = group
        .matcher
        .as_deref()
        .filter(|_| event.matcher_field().is_some());
    let matcher = match Matcher::parse(pattern, syntax(event)) {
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
        match handler.into_hook(event, &matcher, identity) {
            Ok(hook) => parsed.hooks.push(hook),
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "os campos são os do arquivo do Claude Code, um por chave"
)]
struct RawHandler {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    shell: Option<String>,
    #[serde(default, rename = "async")]
    background: bool,
    #[serde(default)]
    async_rewake: bool,
    #[serde(default)]
    timeout: Option<f64>,
    #[serde(default, rename = "if")]
    condition: Option<String>,
    #[serde(default)]
    status_message: Option<String>,
    #[serde(default)]
    on_failure: Option<String>,
    #[serde(default)]
    once: bool,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: Option<Map<String, Value>>,
    #[serde(default)]
    allowed_env_vars: Vec<String>,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    /// Lido como valor, para um `input` que não é objeto deixar de fora só o hook, e não o grupo.
    #[serde(default)]
    input: Option<Value>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    continue_on_block: bool,
}

impl RawHandler {
    fn into_hook(
        self,
        event: HookEvent,
        matcher: &Matcher,
        identity: Identity,
    ) -> Result<Hook, String> {
        let timeout = self
            .timeout
            .map(Duration::try_from_secs_f64)
            .transpose()
            .map_err(|_| "o `timeout` precisa ser um número de segundos ≥ 0")?;
        let condition = self
            .condition
            .as_deref()
            .map(Rule::parse)
            .transpose()
            .map_err(|error| error.to_string())?;
        let on_failure = match self.on_failure.as_deref() {
            None | Some("continue") => OnFailure::Continue,
            Some("block") => OnFailure::Block,
            Some(other) => {
                return Err(format!(
                    "o `onFailure` `{other}` não é `continue` nem `block`"
                ));
            }
        };
        Ok(Hook {
            event,
            matcher: matcher.clone(),
            condition,
            timeout,
            status_message: self
                .status_message
                .clone()
                .filter(|text| !text.trim().is_empty()),
            on_failure,
            once: self.once,
            identity,
            environment: Vec::new(),
            provenance: Provenance::Personal,
            handler: self.into_handler()?,
        })
    }

    fn into_handler(self) -> Result<Handler, String> {
        match self.kind.as_str() {
            "command" => {
                let command = self
                    .command
                    .filter(|command| !command.trim().is_empty())
                    .ok_or("o hook `command` precisa de `command`")?;
                let shell = match self.shell.as_deref() {
                    None | Some("bash") => Shell::Bash,
                    Some("powershell") => Shell::PowerShell,
                    Some(other) => {
                        return Err(format!("o `shell` `{other}` não é `bash` nem `powershell`"));
                    }
                };
                let run = if self.async_rewake {
                    Run::Rewake
                } else if self.background {
                    Run::Background
                } else {
                    Run::Wait
                };
                Ok(Handler::Command(Command {
                    command,
                    args: self.args,
                    shell,
                    run,
                }))
            }
            "http" => self.into_http().map(Handler::Http),
            "mcp_tool" => self.into_mcp_tool().map(Handler::McpTool),
            "prompt" => {
                let prompt = self
                    .prompt
                    .filter(|prompt| !prompt.trim().is_empty())
                    .ok_or("o hook `prompt` precisa de `prompt`")?;
                Ok(Handler::Prompt(Prompt {
                    prompt,
                    model: self.model.filter(|model| !model.trim().is_empty()),
                    continue_on_block: self.continue_on_block,
                }))
            }
            "agent" => Ok(Handler::NotRun(self.kind)),
            other => Err(format!("o tipo `{other}` não existe no Claude Code")),
        }
    }

    fn into_mcp_tool(self) -> Result<McpTool, String> {
        let filled = |field: Option<String>, name: &str| {
            field
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| format!("o hook `mcp_tool` precisa de `{name}`"))
        };
        let input = match self.input {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(input)) => input,
            Some(_) => return Err("o `input` do hook `mcp_tool` precisa ser um objeto".to_owned()),
        };
        Ok(McpTool {
            server: filled(self.server, "server")?,
            tool: filled(self.tool, "tool")?,
            input,
        })
    }

    fn into_http(self) -> Result<Http, String> {
        let url = self
            .url
            .filter(|url| !url.trim().is_empty())
            .ok_or("o hook `http` precisa de `url`")?;
        if !Url::parse(&url).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https")) {
            return Err(format!("a `url` `{url}` não é uma URL http ou https"));
        }
        let headers = self
            .headers
            .unwrap_or_default()
            .into_iter()
            .map(|(name, value)| match value {
                Value::String(value) if HeaderName::from_bytes(name.as_bytes()).is_ok() => {
                    Ok((name, value))
                }
                Value::String(_) => Err(format!("o header `{name}` não tem um nome válido")),
                _ => Err(format!("o header `{name}` precisa ser um texto")),
            })
            .collect::<Result<_, _>>()?;
        Ok(Http {
            url,
            headers,
            allowed_env_vars: self.allowed_env_vars,
        })
    }
}
