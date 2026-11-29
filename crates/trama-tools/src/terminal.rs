//! `terminal`: roda um comando com `/bin/sh -c` num PTY novo por chamada, no checkout ou no home
//! (H12). Em primeiro plano, a chamada só volta quando o comando sai, e a sessão dele sai junto.
//!
//! O modelo recebe a saída visível do terminal seguida de uma linha com o desfecho.
//!
//! A call can also start the command in the background, or address a background terminal by its
//! `term_…` handle (#175, H12 revised): [`request`] reads which of them the call asks for, with
//! the reference's refusals. Running a background terminal is the caller's: [`run`] refuses it.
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

- Each new command starts a new `/bin/sh` in a new interactive terminal (a PTY), in the checkout \
root unless `home` is set, so nothing carries over between calls: chain dependent steps with \
`&&`. Calls with `session_id` address an existing process.
- A foreground call returns only when the command exits. Use `timeout_ms` to bound commands that \
follow or stream (`--watch`, `-f`); the user's maximum terminal timeout always applies to \
foreground commands.
- On this machine when the desktop runtime is running, set `background: true` to run a command you don't need to wait for, such as a dev server, a \
watcher, or a long build. The call returns a `term_...` handle as soon as the command starts, and \
the command keeps running after your turn ends. When it exits, times out, or a person stops it, a \
`<terminal-notification>` message tells you, so don't poll it to wait. \
`{\"session_id\": \"<handle>\"}` returns its status and output so far, \
`{\"session_id\": \"<handle>\", \"stop\": true}` stops it, and `{\"list\": true}` lists this \
thread's background terminals.
- A command that waits for input hangs until it times out or the user interrupts it. Pagers are \
already disabled; prepend `GIT_EDITOR=true ` to Git commands that may open an editor, set \
`EDITOR=true` for other commands, and pass non-interactive or assume-yes flags instead of \
answering prompts.
- Long output is retained in pages, and the latest page comes first; read the earlier ones with \
read_tool_output. Don't trim output with `head`, `tail` or similar filters: paging already bounds \
what you receive, and trimming only loses information. Narrow the command itself instead.";

/// The refusal of a call that needs background terminals where there are none, as the reference's.
pub const NO_BACKGROUND: &str =
    "Background terminals are not available in this thread. Run the command without `background`.";

/// How a background terminal's handle starts.
pub const HANDLE_PREFIX: &str = "term_";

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
    #[serde(default)]
    command: Option<String>,
    /// Roda o comando na pasta home, no lugar do checkout.
    #[serde(default)]
    home: Option<bool>,
    /// O maior tempo do comando, em milissegundos; 0 vale como omitido.
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    background: Option<bool>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    stop: Option<bool>,
    #[serde(default)]
    list: Option<bool>,
}

/// A new command a call runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub command: String,
    /// Runs in the home directory instead of the checkout.
    pub home: bool,
    /// The longest the command may run, in milliseconds; `None` for omitted or 0.
    pub timeout_ms: Option<u64>,
    /// Starts it in the background and returns its handle at once.
    pub background: bool,
}

/// What a call asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Run(Run),
    /// The status and output so far of the background terminal with the handle.
    Status(String),
    /// Stops the background terminal with the handle.
    Stop(String),
    /// The thread's background terminals.
    List,
}

/// Reads what the call asks for, refusing the shapes the reference refuses with its messages.
pub fn request(input: Value) -> Result<Request, String> {
    let input: Input = parse(input)?;
    if input.list == Some(true) {
        return if input.new_command() || input.session_id.is_some() || input.stop.is_some() {
            Err("`list` takes no other fields".to_owned())
        } else {
            Ok(Request::List)
        };
    }
    match input.session_id.clone() {
        Some(handle) => addressed(&input, handle),
        None => new_command(input),
    }
}

impl Input {
    /// Whether the call sets a field of a new command.
    const fn new_command(&self) -> bool {
        self.command.is_some()
            || self.home.is_some()
            || self.timeout_ms.is_some()
            || self.background.is_some()
    }
}

/// A call that addresses a background terminal by its handle.
fn addressed(input: &Input, handle: String) -> Result<Request, String> {
    if input.new_command() {
        return Err(
            "`session_id` addresses an existing background terminal, so it cannot be \
                    combined with `command`, `home`, `timeout_ms`, or `background`"
                .to_owned(),
        );
    }
    if !valid_handle(&handle) {
        return Err(format!(
            "invalid terminal id `{handle}`; expected `{HANDLE_PREFIX}` followed by 12 lowercase \
             hex digits"
        ));
    }
    Ok(if input.stop == Some(true) {
        Request::Stop(handle)
    } else {
        Request::Status(handle)
    })
}

/// A call that runs a new command.
fn new_command(input: Input) -> Result<Request, String> {
    if input.stop == Some(true) {
        return Err(
            "`stop` requires the `session_id` of the background terminal to stop".to_owned(),
        );
    }
    let command = input.command.unwrap_or_default();
    if command.trim().is_empty() {
        return Err("Command cannot be empty".to_owned());
    }
    Ok(Request::Run(Run {
        command,
        home: input.home.unwrap_or(false),
        timeout_ms: input.timeout_ms.filter(|&millis| millis > 0),
        background: input.background.unwrap_or(false),
    }))
}

/// Whether the text is a background terminal's handle: `term_` and 12 lowercase hex digits.
pub fn valid_handle(handle: &str) -> bool {
    handle.strip_prefix(HANDLE_PREFIX).is_some_and(|digits| {
        digits.len() == 12
            && digits
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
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
                "background": {
                    "type": "boolean",
                    "description": "Start the command in the background and return its \
                                    `term_...` handle instead of waiting for it to exit. \
                                    `timeout_ms` still closes it if set; the user's maximum \
                                    terminal timeout does not apply.",
                },
                "session_id": {
                    "type": "string",
                    "description": "The `term_...` handle of an existing background process, \
                                    whose working directory is already fixed. Use alone for \
                                    status and output, or with `stop`. Omit the new-command \
                                    fields (`command`, `home`, `timeout_ms`, `background`) \
                                    and `list`.",
                },
                "stop": {
                    "type": "boolean",
                    "description": "With `session_id`, stops that background terminal.",
                },
                "list": {
                    "type": "boolean",
                    "description": "Lists this thread's background terminals with their \
                                    handles and statuses. Set no other field with it.",
                },
            },
            "additionalProperties": false,
        }),
    }
}

/// Uma descrição curta da chamada: o comando, or what it does with a background terminal.
pub fn summary(input: &Value) -> String {
    if input["list"] == Value::Bool(true) {
        return "list background terminals".to_owned();
    }
    if let Some(handle) = input["session_id"].as_str() {
        let verb = if input["stop"] == Value::Bool(true) {
            "stop"
        } else {
            "inspect"
        };
        return format!("{verb} background terminal {handle}");
    }
    input["command"].as_str().unwrap_or_default().to_owned()
}

/// Roda o comando até ele sair, passar do limite ou a chamada ser cancelada.
///
/// Devolve o que o terminal mostrou com a linha do desfecho. `wrap` recebe o comando antes de ele
/// começar, como o sandbox, e o erro dele diz por que o comando não rodou. A call that needs a
/// background terminal is refused with [`NO_BACKGROUND`]: this caller has none.
pub async fn run(
    input: Value,
    context: &Context,
    shell: Shell,
    wrap: impl FnOnce(Command) -> Result<Command, String>,
) -> Output {
    match request(input) {
        Ok(Request::Run(run)) if !run.background => foreground(&run, context, shell, wrap).await,
        Ok(_) => Output::error(NO_BACKGROUND),
        Err(error) => Output::error(error),
    }
}

/// Runs the command in the foreground, as [`run`] does.
pub async fn foreground(
    input: &Run,
    context: &Context,
    shell: Shell,
    wrap: impl FnOnce(Command) -> Result<Command, String>,
) -> Output {
    let limit = limit(input.timeout_ms, shell.max_timeout);
    let mut process = match prepare(input, context, shell, wrap).and_then(|prepared| {
        Process::spawn(
            &prepared.program,
            prepared.args,
            &prepared.dir,
            prepared.env,
        )
        .map_err(|error| format!("The command could not start: {error}"))
    }) {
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

/// What starts a command: the program, its arguments, its directory and its whole environment.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub dir: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

/// Prepares the command in its directory, as `wrap` leaves it. Returns why it would not run.
pub fn prepare(
    input: &Run,
    context: &Context,
    shell: Shell,
    wrap: impl FnOnce(Command) -> Result<Command, String>,
) -> Result<Prepared, String> {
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
    Ok(Prepared {
        program: command.program,
        args: command.args,
        dir,
        env,
    })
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
pub fn visible(output: &[u8]) -> String {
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

/// The line of how a command ended: its exit code or the signal that killed it.
pub fn exit_line(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("Process exited with code {code}"),
        (None, Some(signal)) => format!("Process was killed by signal {signal}"),
        (None, None) => "Process ended without an exit status".to_owned(),
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
