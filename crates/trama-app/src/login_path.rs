//! The `PATH` of the person's login shell, for the app the Dock or the Finder opens (#157).
//!
//! macOS starts an app from the Dock or the Finder with the system's short `PATH`, without what
//! the person's profile adds, so `gh`, `node` and the ACP agents would be missing from the turns.
//! The app then asks the login shell for its `PATH` and starts again with it, once, before any
//! thread runs. From a terminal, the app already has the shell's `PATH` and starts as it is.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// Marks the process that already started again with the login shell's `PATH`.
pub const LOGIN_PATH_MARK: &str = "TRAMA_LOGIN_PATH_LOADED";

/// Whether the app should take the login shell's `PATH`: it did not start from a terminal and has
/// not started again for it yet.
pub const fn wanted(from_terminal: bool, relaunched: bool) -> bool {
    !from_terminal && !relaunched
}

/// The `PATH` the login shell `shell` sets up, if it answers with one.
pub async fn login_path(shell: &Path) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt as _;

    const MARKER: &str = "__TRAMA_LOGIN_PATH__";
    let script = format!("printf '\\000%s\\000%s\\000' {MARKER} \"$PATH\"");
    let mut command = tokio::process::Command::new(shell);
    command
        .args(["-l", "-i", "-c", &script])
        .env_clear()
        .envs(
            ["HOME", "USER", "LOGNAME", "SHELL", "TMPDIR"]
                .into_iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
        )
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(30), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = output
        .stdout
        .split(|byte| *byte == 0)
        .skip_while(|cell| *cell != MARKER.as_bytes())
        .nth(1)
        .filter(|path| !path.is_empty())?;
    Some(OsString::from_vec(path.to_vec()))
}

/// Starts the app again in this process with the `PATH`, marked so it does not start again; it
/// returns only when that fails.
#[cfg(unix)]
pub fn relaunch(path: &OsStr) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => return error,
    };
    std::process::Command::new(executable)
        .args(std::env::args_os().skip(1))
        .env("PATH", path)
        .env(LOGIN_PATH_MARK, "1")
        .exec()
}

/// Takes the login shell's `PATH` when the app came from the Dock or the Finder: it starts again
/// with it, or goes on as it is when the shell does not answer or the `PATH` is the same.
#[cfg(unix)]
pub fn adopt() {
    use std::io::IsTerminal as _;
    if !wanted(
        std::io::stdin().is_terminal(),
        std::env::var_os(LOGIN_PATH_MARK).is_some(),
    ) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let shell = trama_runtime::user_shell();
    let Some(path) = runtime.block_on(login_path(&shell)) else {
        tracing::warn!(shell = %shell.display(), "the login shell gave no PATH");
        return;
    };
    drop(runtime);
    if std::env::var_os("PATH").as_deref() == Some(path.as_os_str()) {
        return;
    }
    let error = relaunch(&path);
    tracing::warn!(%error, "the app did not start again with the login shell's PATH");
}
