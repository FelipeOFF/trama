//! `terminal`: roda um comando com `/bin/sh -c` num PTY novo por chamada, no checkout ou no home
//! (H12). Não há background: a chamada só volta quando o comando sai, e a sessão dele sai junto.
//!
//! O modelo recebe a saída visível do terminal seguida de uma linha com o desfecho.
//!
//! Quem chama decide o que o comando enxerga além do checkout ([`Shell`]): o ambiente inteiro, o
//! home e o maior tempo. O sandbox também é dele: o runtime embrulha o comando local antes de ele
//! começar.

use std::ffi::OsString;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pty::Process;
use crate::{Context, Definition, Output, parse};

/// O nome da tool.
pub const NAME: &str = "terminal";

/// O shell que roda cada comando.
pub const SHELL: &str = "/bin/sh";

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

/// As variáveis que quem chama põe no ambiente de todo comando.
///
/// Um terminal sem recursos, para os programas não pintarem a saída nem desenharem barras, e os
/// pagers trocados pelo `cat`, para nada esperar uma tecla.
pub const ENVIRONMENT: [(&str, &str); 3] =
    [("TERM", "dumb"), ("PAGER", "cat"), ("GIT_PAGER", "cat")];

/// As sequências de escape do terminal: as de controle (`ESC [`, cores e cursor), as de sistema
/// (`ESC ]`, como o título da janela), terminadas por BEL ou `ESC \`, e as de dois caracteres.
static ESCAPES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)?|[@-Z\\-_])").ok()
});

/// A saída de cancelamento do terminal, depois do que ele já mostrou (H22).
const INTERRUPTED: &str = "Command was interrupted by the user";

/// O que o comando enxerga além do checkout, decidido por quem chama.
#[derive(Debug, Clone, Default)]
pub struct Shell {
    /// A pasta home da pessoa: onde o comando roda quando a chamada pede.
    pub home: Option<PathBuf>,
    /// O ambiente inteiro do comando: ele não herda nada do processo que o sobe.
    pub env: Vec<(OsString, OsString)>,
    /// O maior tempo de um comando, que o `timeout_ms` da chamada só encurta; `None` sem limite.
    pub max_timeout: Option<Duration>,
}

/// O programa e os argumentos que rodam o comando, antes de ele começar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: OsString,
    pub args: Vec<OsString>,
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

/// O nome, a descrição e o schema da tool.
pub fn definition() -> Definition {
    Definition {
        name: NAME.to_owned(),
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

/// Uma descrição curta da chamada: o comando.
pub fn summary(input: &Value) -> String {
    input["command"].as_str().unwrap_or_default().to_owned()
}

/// Roda o comando até ele sair, passar do limite ou a chamada ser cancelada.
///
/// Devolve o que o terminal mostrou com a linha do desfecho. `wrap` recebe o comando antes de ele
/// começar, como o sandbox, e o erro dele diz por que o comando não rodou.
pub async fn run(
    input: Value,
    context: &Context,
    shell: Shell,
    wrap: impl FnOnce(Command) -> Result<Command, String>,
) -> Output {
    let input: Input = match parse(input) {
        Ok(input) => input,
        Err(error) => return Output::error(error),
    };
    let limit = limit(input.timeout_ms, shell.max_timeout);
    let mut process = match start(&input, context, shell, wrap) {
        Ok(process) => process,
        Err(refusal) => return Output::error(refusal),
    };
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

/// Começa o comando no seu diretório, como `wrap` o deixa. Devolve por que o comando não rodou.
fn start(
    input: &Input,
    context: &Context,
    shell: Shell,
    wrap: impl FnOnce(Command) -> Result<Command, String>,
) -> Result<Process, String> {
    let dir = if input.home {
        shell
            .home
            .ok_or("The home directory is unknown, so the command did not run.")?
    } else {
        context
            .start
            .clone()
            .unwrap_or_else(|| context.root.clone())
    };
    let command = wrap(Command {
        program: SHELL.into(),
        args: vec!["-c".into(), input.command.clone().into()],
    })?;
    let mut env = shell.env;
    if trama_core::Folders::of(&context.root, &context.members).is_virtual() {
        // A raiz do workspace virtual tem um link por membro: `cd <apelido>` chega a qualquer um.
        env.retain(|(name, _)| name != "CDPATH");
        let mut cdpath = OsString::from(".:");
        cdpath.push(&context.root);
        env.push(("CDPATH".into(), cdpath));
    }
    Process::spawn(&command.program, command.args, &dir, env)
        .map_err(|error| format!("The command could not start: {error}"))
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
    fn output(self, shown: &str) -> Output {
        match self {
            Self::Exited(Ok(status)) => Output {
                is_error: !status.success(),
                ..Output::ok(ended(shown, &exit_line(status)))
            },
            Self::Exited(Err(error)) => Output::error(ended(
                shown,
                &format!("The command's exit status could not be read: {error}"),
            )),
            Self::TimedOut(limit) => Output::error(ended(
                shown,
                &format!(
                    "Command timed out after {} ms and was killed. Its cleanup may not have \
                     run, so locks, temporary files or partial changes it left behind can \
                     break later commands.",
                    limit.as_millis()
                ),
            )),
            Self::Interrupted => Output::error(ended(shown, INTERRUPTED)),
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

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
