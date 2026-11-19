//! `terminal`: roda um comando com `/bin/sh -c` num PTY novo por chamada, no checkout ou no home
//! (H12). Não há background: a chamada só volta quando o comando sai, e a sessão dele sai junto.
//!
//! O modelo recebe a saída visível do terminal seguida de uma linha com o desfecho.

use std::ffi::OsStr;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::pty::Process;
use super::{Tool, ToolContext, ToolFuture, ToolOutput, parse};
use crate::{Settings, SettingsError};

/// A setting do maior tempo de cada comando do terminal, em milissegundos. Sem ela, ou com 0, não
/// há limite; o `timeout_ms` da chamada só encurta o limite.
pub const MAX_TERMINAL_TIMEOUT_SETTING: &str = "terminal.max_timeout_ms";

/// O shell que roda cada comando.
const SHELL: &str = "/bin/sh";

const DESCRIPTION: &str = "Runs a shell command and returns what it printed, stdout and stderr \
interleaved in the order they were written, followed by how it ended.

- Each call starts a new `/bin/sh` in a new interactive terminal (a PTY), in the checkout root \
unless `home` is set, so nothing carries over between calls: chain dependent steps with `&&`.
- The call returns only when the command exits; nothing keeps running after it. Don't start \
servers or watchers that never exit, and bound commands that follow or stream (`--watch`, `-f`) \
with `timeout_ms`.
- A command that waits for input hangs until it times out or the user interrupts it. Pagers are \
already disabled; prepend `GIT_EDITOR=true ` to Git commands that may open an editor, set \
`EDITOR=true` for other commands, and pass non-interactive or assume-yes flags instead of \
answering prompts.
- Long output is retained in pages, and the latest page comes first; read the earlier ones with \
read_tool_output. Don't trim output with `head`, `tail` or similar filters: paging already bounds \
what you receive, and trimming only loses information. Narrow the command itself instead.";

/// As variáveis que todo comando recebe: um terminal sem recursos, para os programas não pintarem
/// a saída nem desenharem barras, e os pagers trocados pelo `cat`, para nada esperar uma tecla.
const ENVIRONMENT: [(&str, &str); 3] = [("TERM", "dumb"), ("PAGER", "cat"), ("GIT_PAGER", "cat")];

/// As sequências de escape do terminal: as de controle (`ESC [`, cores e cursor), as de sistema
/// (`ESC ]`, como o título da janela), terminadas por BEL ou `ESC \`, e as de dois caracteres.
static ESCAPES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)?|[@-Z\\-_])").ok()
});

/// A saída de cancelamento do terminal, depois do que ele já mostrou (H22).
const INTERRUPTED: &str = "Command was interrupted by the user";

pub struct Terminal;

/// O que as settings do workspace decidem nos comandos do terminal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TerminalSettings {
    /// O maior tempo de um comando ([`MAX_TERMINAL_TIMEOUT_SETTING`]); `None` sem limite.
    pub max_timeout: Option<Duration>,
}

impl TerminalSettings {
    /// As settings do terminal; um valor do tipo errado é recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self {
            max_timeout: settings
                .get::<u64>(MAX_TERMINAL_TIMEOUT_SETTING)?
                .filter(|&millis| millis > 0)
                .map(Duration::from_millis),
        })
    }
}

/// O que os comandos do terminal enxergam além do checkout.
#[derive(Debug, Clone, Default)]
pub struct TerminalContext {
    /// A pasta home da pessoa, onde o comando roda quando a chamada pede.
    pub home: Option<PathBuf>,
    pub settings: TerminalSettings,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    command: String,
    /// Roda o comando na pasta home, no lugar do checkout.
    #[serde(default)]
    home: bool,
    /// O maior tempo do comando, em milissegundos; 0 vale como omitido.
    #[serde(default)]
    timeout_ms: Option<u64>,
}

impl Tool for Terminal {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "terminal".to_owned(),
            description: DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The command, run with /bin/sh -c.",
                    },
                    "home": {
                        "type": "boolean",
                        "description": "Run in the user's home directory instead of the \
                                        checkout. Set this only when the request is about \
                                        something outside the project.",
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "The longest the command may run, in milliseconds; \
                                        past it the command is killed and the output so far is \
                                        returned. The user's maximum terminal timeout caps \
                                        it. Omitted or 0, only that maximum applies, if set.",
                    },
                },
                "required": ["command"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["command"].as_str().unwrap_or_default().to_owned()
    }

    fn latest_page_first(&self) -> bool {
        true
    }

    fn records_cancellation(&self) -> bool {
        true
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { run(input, context).await })
    }
}

async fn run(input: Value, context: ToolContext) -> ToolOutput {
    let input: Input = match parse(input) {
        Ok(input) => input,
        Err(error) => return ToolOutput::error(error),
    };
    let dir = if input.home {
        match &context.terminal.home {
            Some(home) => home.clone(),
            None => {
                return ToolOutput::error(
                    "The home directory is unknown, so the command did not run.",
                );
            }
        }
    } else {
        context.root.clone()
    };
    let args = [OsStr::new("-c"), OsStr::new(&input.command)];
    let env = ENVIRONMENT.map(|(name, value)| (OsStr::new(name), OsStr::new(value)));
    let mut process = match Process::spawn(OsStr::new(SHELL), args, &dir, env) {
        Ok(process) => process,
        Err(error) => return ToolOutput::error(format!("The command could not start: {error}")),
    };
    let limit = limit(input.timeout_ms, context.terminal.settings.max_timeout);
    let end = tokio::select! {
        status = process.wait() => End::Exited(status),
        () = expire(limit) => End::TimedOut(limit.unwrap_or_default()),
        () = context.cancel.cancelled() => End::Interrupted,
    };
    if !matches!(end, End::Exited(_)) {
        process.stop().await;
    }
    end.output(&visible(process.output()))
}

/// Como o comando terminou.
enum End {
    /// O shell saiu sozinho.
    Exited(io::Result<ExitStatus>),
    /// O comando passou do limite e foi morto.
    TimedOut(Duration),
    /// O turno foi cancelado com o comando rodando (H22).
    Interrupted,
}

impl End {
    /// O que o modelo recebe: o que o terminal mostrou e a linha do desfecho.
    fn output(self, shown: &str) -> ToolOutput {
        match self {
            Self::Exited(Ok(status)) => ToolOutput {
                content: ended(shown, &exit_line(status)),
                is_error: !status.success(),
            },
            Self::Exited(Err(error)) => ToolOutput::error(ended(
                shown,
                &format!("The command's exit status could not be read: {error}"),
            )),
            Self::TimedOut(limit) => ToolOutput::error(ended(
                shown,
                &format!(
                    "Command timed out after {} ms and was killed. Its cleanup may not have \
                     run, so locks, temporary files or partial changes it left behind can \
                     break later commands.",
                    limit.as_millis()
                ),
            )),
            Self::Interrupted => ToolOutput::error(ended(shown, INTERRUPTED)),
        }
    }
}

/// O limite do comando: o da chamada, encurtado pelo máximo das settings.
fn limit(requested: Option<u64>, max: Option<Duration>) -> Option<Duration> {
    let requested = requested
        .filter(|&millis| millis > 0)
        .map(Duration::from_millis);
    match (requested, max) {
        (Some(requested), Some(max)) => Some(requested.min(max)),
        (requested, max) => requested.or(max),
    }
}

/// Espera o limite passar; sem limite, nunca termina.
async fn expire(limit: Option<Duration>) {
    match limit {
        Some(limit) => tokio::time::sleep(limit).await,
        None => std::future::pending().await,
    }
}

/// O texto que o terminal mostrou: sem as sequências de escape e com cada linha como ficou na
/// tela, quando um `\r` volta ao começo dela e escreve por cima, como numa barra de progresso.
fn visible(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output).replace("\r\n", "\n");
    let text = match &*ESCAPES {
        Some(escapes) => escapes.replace_all(&text, "").into_owned(),
        None => text,
    };
    text.split('\n')
        .map(overwritten)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A linha como fica na tela: cada trecho depois de um `\r` escreve por cima do começo dela.
fn overwritten(line: &str) -> String {
    let mut shown: Vec<char> = Vec::new();
    for stretch in line.split('\r') {
        for (column, character) in stretch.chars().enumerate() {
            match shown.get_mut(column) {
                Some(cell) => *cell = character,
                None => shown.push(character),
            }
        }
    }
    shown.into_iter().collect()
}

/// A saída seguida da linha do desfecho.
fn ended(shown: &str, line: &str) -> String {
    if shown.is_empty() || shown.ends_with('\n') {
        format!("{shown}{line}")
    } else {
        format!("{shown}\n{line}")
    }
}

fn exit_line(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("Process exited with code {code}"),
        (None, Some(signal)) => format!("Process was killed by signal {signal}"),
        (None, None) => "Process ended without an exit status".to_owned(),
    }
}
