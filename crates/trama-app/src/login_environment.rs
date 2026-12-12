//! The environment of the person's login shell, for the app the Dock or the Finder opens (#157,
//! #211).
//!
//! macOS starts an app from the Dock or the Finder with the system's short environment, without
//! what the person's profile and rc add: the `PATH` of `gh`, `node` and the ACP agents, and the
//! API keys exported there. The app then asks the login shell for its whole environment, as the
//! reference does, and starts again with it on top of its own, once, before any thread runs. From
//! a terminal, the app already has the shell's environment and starts as it is.
//!
//! The reference sets the variables in its own process; the Trama starts again with them instead,
//! because changing the environment of a running process is not safe.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Marks the process that already started again with the login shell's environment.
pub const LOGIN_ENVIRONMENT_MARK: &str = "TRAMA_LOGIN_ENVIRONMENT_LOADED";

/// The variables of the login shell the app leaves out, as the reference does: the depth of the
/// shell that printed the environment would make the shells the app opens start one level deeper.
const LEFT_OUT: [&str; 1] = ["SHLVL"];

/// Whether the app should take the login shell's environment: it did not start from a terminal
/// and has not started again for it yet.
pub const fn wanted(from_terminal: bool, relaunched: bool) -> bool {
    !from_terminal && !relaunched
}

/// The variables the app starts again with: those the login shell `shell` sets up that the app
/// does not already have with the same value.
///
/// `None` when the app goes on as it is: it started from a terminal or already started again,
/// nothing changes, or the shell fails or does not answer within `patience`, which is logged as a
/// warning.
pub fn plan(
    from_terminal: bool,
    relaunched: bool,
    shell: &Path,
    patience: Duration,
) -> Option<BTreeMap<OsString, OsString>> {
    if !wanted(from_terminal, relaunched) {
        return None;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::warn!(%error, "the app goes on without the login shell's environment");
            return None;
        }
    };
    let environment = match runtime.block_on(trama_runtime::login_shell_environment_within(
        shell, patience,
    )) {
        Ok(environment) => environment,
        Err(error) => {
            // The error names the shell and how it failed, never a variable's value.
            tracing::warn!(%error, "the app goes on without the login shell's environment");
            return None;
        }
    };
    let changes: BTreeMap<_, _> = environment
        .into_iter()
        .filter(|(key, value)| {
            !LEFT_OUT.iter().any(|left_out| key == left_out)
                && std::env::var_os(key).as_ref() != Some(value)
        })
        .collect();
    (!changes.is_empty()).then_some(changes)
}

/// How long the login shell has (L179): `login_shell.timeout` of the instance's settings, read
/// before the app opens the instance, or the default without an instance.
fn patience() -> Duration {
    trama_runtime::Instance::from_env()
        .map_or(trama_runtime::DEFAULT_LOGIN_SHELL_TIMEOUT, |instance| {
            trama_runtime::login_shell_timeout(&instance)
        })
}

#[cfg(unix)]
fn relaunch_command(changes: BTreeMap<OsString, OsString>) -> std::io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(std::env::args_os().skip(1))
        .envs(changes)
        .env(LOGIN_ENVIRONMENT_MARK, "1");
    Ok(command)
}

/// Takes the login shell's environment when the app came from the Dock or the Finder: it starts
/// again with it, or goes on as it is when the shell does not answer or nothing changes.
#[cfg(unix)]
pub fn adopt(replace_process: impl FnOnce(&mut Command) -> std::io::Error) {
    use std::io::IsTerminal as _;
    let Some(changes) = plan(
        std::io::stdin().is_terminal(),
        std::env::var_os(LOGIN_ENVIRONMENT_MARK).is_some(),
        &trama_runtime::user_shell(),
        patience(),
    ) else {
        return;
    };
    let error = match relaunch_command(changes) {
        Ok(mut command) => replace_process(&mut command),
        Err(error) => error,
    };
    tracing::warn!(%error, "the app did not start again with the login shell's environment");
}
