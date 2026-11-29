//! O `terminal` do turno local, com a implementação do `trama-tools` (J28): o runtime decide o
//! ambiente do comando, o home, o maior tempo e o sandbox (H13), que só vale aqui.
//!
//! The background commands (#175) run on this instance, in the thread's registry of terminals
//! ([`crate::agent_terminals`]): only their call's `timeout_ms` closes them.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use trama_llm::{ToolDefinition, credentials};
use trama_remote_protocol::method;
use trama_tools::terminal::{self, Command, ENVIRONMENT, NO_BACKGROUND, Request, Run, Shell};

use super::checkout::{offered, remote, with_environment};
use super::sandbox::Policy;
use super::{Tool, ToolContext, ToolFuture, ToolOutput};
use crate::agent_terminals::BackgroundTerminals;
use crate::environments::{self, Placement};
use crate::{Settings, SettingsError};

/// A setting do sandbox do terminal (H13), desligada por padrão: ligada, cada comando roda no
/// sandbox do sistema, e onde não há sandbox o comando não roda.
pub const SANDBOX_SETTING: &str = "sandbox.enabled";

/// A setting do maior tempo de cada comando do terminal, em milissegundos. Sem ela, ou com 0, não
/// há limite; o `timeout_ms` da chamada só encurta o limite.
pub const MAX_TERMINAL_TIMEOUT_SETTING: &str = "terminal.max_timeout_ms";

/// O que a descrição ganha com o sandbox ligado, para o modelo entender uma escrita recusada.
const SANDBOX_NOTE: &str = "\n\n## Sandbox\n\nEvery command runs inside an OS sandbox. It can read \
any file and use the network, but it can write only inside the checkout, the temporary directory \
in `$TMPDIR` and the common package caches, and Git configuration, hooks and attributes are \
read-only. A write anywhere else fails with `Operation not permitted`: when that happens, tell the \
user what was blocked instead of working around it.";

pub struct Terminal;

/// O que as settings do workspace decidem nos comandos do terminal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TerminalSettings {
    /// O maior tempo de um comando ([`MAX_TERMINAL_TIMEOUT_SETTING`]); `None` sem limite.
    pub max_timeout: Option<Duration>,
    /// Se cada comando roda no sandbox ([`SANDBOX_SETTING`]).
    pub sandbox: bool,
}

impl TerminalSettings {
    /// As settings do terminal; um valor do tipo errado é recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self {
            max_timeout: settings
                .get::<u64>(MAX_TERMINAL_TIMEOUT_SETTING)?
                .filter(|&millis| millis > 0)
                .map(Duration::from_millis),
            sandbox: settings.get(SANDBOX_SETTING)?.unwrap_or(false),
        })
    }
}

/// O que os comandos do terminal enxergam além do checkout.
#[derive(Debug, Clone, Default)]
pub struct TerminalContext {
    /// A pasta home da pessoa: o `HOME` dos comandos e onde o comando roda quando a chamada pede.
    pub home: Option<PathBuf>,
    /// A pasta temporária: o `TMPDIR` dos comandos e, no sandbox, onde eles podem escrever.
    pub temp: PathBuf,
    pub settings: TerminalSettings,
    /// The thread's background terminals (#175); `None` where there are none.
    pub background: Option<BackgroundTerminals>,
}

impl Tool for Terminal {
    fn definition(&self) -> ToolDefinition {
        with_environment(offered(terminal::definition()))
    }

    fn summary(&self, input: &Value) -> String {
        terminal::summary(input)
    }

    fn latest_page_first(&self) -> bool {
        true
    }

    fn records_cancellation(&self) -> bool {
        true
    }

    fn runs_in_environments(&self) -> bool {
        true
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move {
            let placement = match context.environments.placement(&input) {
                Ok(placement) => placement,
                Err(error) => return ToolOutput::error(error),
            };
            let input = environments::without_environment(input);
            let request = match terminal::request(input.clone()) {
                Ok(request) => request,
                Err(error) => return ToolOutput::error(error),
            };
            let background = match request {
                Request::Run(run) if run.background => Some(run),
                Request::Run(_) => None,
                other => return addressed(other, context.terminal.background.as_ref()),
            };
            if let Some(run) = background {
                if matches!(placement, Placement::Remote { .. }) {
                    return ToolOutput::error(
                        "Background terminals aren't available where this command runs.",
                    );
                }
                return started(&run, &context);
            }
            if let Placement::Remote { name, connection } = placement {
                // Sem sandbox lá (R16); o maior tempo das settings vale também lá.
                let input = capped(input, context.terminal.settings.max_timeout);
                let output =
                    remote(&name, &connection, method::TERMINAL_RUN, input, &context).await;
                context.environments.notify(&connection);
                return output;
            }
            let terminal = &context.terminal;
            let shell = Shell {
                home: terminal.home.clone(),
                env: environment(terminal),
                max_timeout: terminal.settings.max_timeout,
            };
            let sandboxed = |command: Command| sandboxed(&context, command);
            let output = terminal::run(input, &context.checkout(), shell, sandboxed).await;
            ToolOutput::of(output, &context.instructions)
        })
    }
}

/// What a call that addresses the thread's background terminals gets.
fn addressed(request: Request, background: Option<&BackgroundTerminals>) -> ToolOutput {
    let Some(background) = background else {
        return ToolOutput::error(NO_BACKGROUND);
    };
    let answer = match request {
        Request::Status(handle) => background.status(&handle),
        Request::Stop(handle) => background.stop(&handle),
        Request::List => Ok(background.list()),
        Request::Run(_) => Err(NO_BACKGROUND.to_owned()),
    };
    ToolOutput::from(answer)
}

/// Starts the command in the background, as the foreground one would run but for the maximum
/// timeout of the settings, which does not apply.
fn started(run: &Run, context: &ToolContext) -> ToolOutput {
    let Some(background) = &context.terminal.background else {
        return ToolOutput::error(NO_BACKGROUND);
    };
    let terminal = &context.terminal;
    let shell = Shell {
        home: terminal.home.clone(),
        env: environment(terminal),
        max_timeout: None,
    };
    let sandboxed = |command: Command| sandboxed(context, command);
    let answer =
        terminal::prepare(run, &context.checkout(), shell, sandboxed).and_then(|prepared| {
            background.start(
                context.redactions.text(&run.command).into_owned(),
                prepared,
                run.timeout_ms.map(Duration::from_millis),
            )
        });
    ToolOutput::from(answer)
}

/// O input com o `timeout_ms` limitado pelo maior tempo das settings, para o comando remoto, que
/// o `trama-remote` roda só com o prazo da chamada.
fn capped(mut input: Value, max: Option<Duration>) -> Value {
    let Some(max) = max else {
        return input;
    };
    let max = u64::try_from(max.as_millis()).unwrap_or(u64::MAX);
    if let Some(fields) = input.as_object_mut() {
        let asked = fields.get("timeout_ms").and_then(Value::as_u64);
        let timeout = asked.map_or(max, |asked| asked.min(max));
        fields.insert("timeout_ms".to_owned(), timeout.into());
    }
    input
}

/// Acrescenta à descrição do terminal, entre as tools do request, o aviso do sandbox.
pub fn describe_sandbox(definitions: &mut [ToolDefinition]) {
    for definition in definitions
        .iter_mut()
        .filter(|tool| tool.name == terminal::NAME)
    {
        definition.description.push_str(SANDBOX_NOTE);
    }
}

/// O comando no sandbox, quando ele está ligado. Devolve por que o comando não rodou.
fn sandboxed(context: &ToolContext, command: Command) -> Result<Command, String> {
    let terminal = &context.terminal;
    if !terminal.settings.sandbox {
        return Ok(command);
    }
    // Num workspace virtual, o comando grava em todos os membros e em nada fora deles (K33).
    let mut roots = trama_tools::roots(&context.root, &context.members);
    // The projects attached to the thread are written to as well (#150).
    roots.extend(context.attached.iter().map(|member| member.root.as_path()));
    let (program, args) = Policy::for_roots(&roots, &terminal.temp, terminal.home.as_deref())
        .wrap(
            std::env::consts::OS,
            &command.program,
            command.args.iter().map(OsString::as_os_str),
        )
        .map_err(|error| {
            format!(
                "The terminal sandbox is enabled, but it could not be set up, so the command did \
                 not run: {error}."
            )
        })?;
    Ok(Command { program, args })
}

/// O ambiente do comando: o do processo do Trama sem as variáveis que guardam credenciais, para
/// nenhuma chave chegar ao modelo pela saída do terminal, mais as variáveis da tool, que valem
/// por cima das herdadas.
fn environment(terminal: &TerminalContext) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !credential(name))
        .collect();
    for (name, value) in ENVIRONMENT {
        env.push((OsString::from(name), OsString::from(value)));
    }
    env.push((
        OsString::from("TMPDIR"),
        terminal.temp.clone().into_os_string(),
    ));
    if let Some(home) = &terminal.home {
        env.push((OsString::from("HOME"), home.clone().into_os_string()));
    }
    env
}

/// Se a variável guarda uma credencial de provider, que um comando do modelo nunca recebe.
fn credential(name: &OsStr) -> bool {
    credentials::credential_env_vars().any(|var| name == OsStr::new(var))
}
