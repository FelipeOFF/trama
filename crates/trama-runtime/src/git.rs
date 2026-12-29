//! O executor do git do runtime, o único: o checkout isolado (ADR 0008) e as edições externas
//! (K25) rodam o git por ele, com a mesma política de ambiente.
//!
//! O git roda com o ambiente do processo, sem as credenciais dos providers nem as variáveis
//! `GIT_*` que um hook do git em volta do Trama deixaria (como o `GIT_DIR`, que escolheria outro
//! repositório), com a pasta home dada, sem pedir senha e sem pegar locks opcionais do índice.

use std::ffi::OsString;
use std::io::{self, Seek as _, Write as _};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use trama_llm::credentials::credential_env_vars;

/// O que um comando do git devolveu.
#[derive(Debug, Clone)]
pub struct Ran {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    /// O stdout sem o fim de linha, quando o comando deu certo.
    pub fn text(&self) -> Option<String> {
        self.success.then(|| self.stdout.trim().to_owned())
    }

    /// Por que o comando falhou, para a pessoa.
    pub fn reason(&self) -> String {
        let stderr = self.stderr.trim();
        if stderr.is_empty() {
            self.stdout.trim().to_owned()
        } else {
            stderr.to_owned()
        }
    }
}

/// O ambiente do git: o do processo, sem credenciais nem `GIT_*`, com a pasta home do runtime.
pub fn environment(home: Option<&Path>) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| {
            let text = name.to_string_lossy();
            !text.starts_with("GIT_") && !credential_env_vars().any(|var| text == var)
        })
        .filter(|(name, _)| home.is_none() || (name != "HOME" && name != "XDG_CONFIG_HOME"))
        .collect();
    if let Some(home) = home {
        env.push(("HOME".into(), home.as_os_str().to_owned()));
    }
    env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    env
}

fn command(env: &[(OsString, OsString)], dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null());
    command
}

impl From<Output> for Ran {
    fn from(output: Output) -> Self {
        Self {
            success: output.status.success(),
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

/// Roda o git em `dir`. Um git que nem sobe vira uma falha com o motivo.
pub fn run(env: &[(OsString, OsString)], dir: &Path, args: &[&str]) -> Ran {
    command(env, dir, args).output().map_or_else(
        |error| Ran {
            success: false,
            code: None,
            stdout: String::new(),
            stderr: format!("o git não rodou: {error}"),
        },
        Ran::from,
    )
}

/// What a git command gave back, with its output as bytes, for the output that is not text, such
/// as a patch of files in any encoding.
#[derive(Debug, Clone)]
pub struct RawRan {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Runs git in `dir` as [`run`] does, with `input` on its standard input, and keeps the output as
/// bytes.
pub fn run_raw(
    env: &[(OsString, OsString)],
    dir: &Path,
    args: &[&str],
    input: Option<&[u8]>,
) -> RawRan {
    let spawned = command(env, dir, args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let failed = |error: std::io::Error| RawRan {
        success: false,
        stdout: Vec::new(),
        stderr: format!("git did not run: {error}"),
    };
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return failed(error),
    };
    // The input goes in from another thread, so a large one never waits on output nobody reads.
    let writer = input.zip(child.stdin.take()).map(|(input, mut stdin)| {
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    let output = child.wait_with_output();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    match output {
        Ok(output) => RawRan {
            success: output.status.success(),
            stdout: output.stdout,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(error) => failed(error),
    }
}

/// Diff commands have their own deadline. Other Git operations can take longer.
pub const DIFF_GIT_TIMEOUT: Duration = Duration::from_secs(30);

pub fn run_with_timeout(
    env: &[(OsString, OsString)],
    dir: &Path,
    args: &[&str],
    timeout: Duration,
) -> io::Result<Ran> {
    run_raw_with_timeout(env, dir, args, None, timeout).map(Ran::from)
}

pub fn run_raw_with_timeout(
    env: &[(OsString, OsString)],
    dir: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<Output> {
    let mut command = command(env, dir, args);
    if let Some(input) = input {
        let mut file = tempfile::tempfile()?;
        file.write_all(input)?;
        file.rewind()?;
        command.stdin(Stdio::from(file));
    }
    timed_output(&mut command, || Instant::now() + timeout).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("git {}: {error} (limit: {timeout:?})", args[0]),
        )
    })
}

fn timed_output(command: &mut Command, deadline: impl FnOnce() -> Instant) -> io::Result<Output> {
    let mut child = command
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = deadline();
    let output = read_output(&mut child, deadline);
    if output.is_err() {
        // Keep the leader unreaped until both pipes close. Its descendants can still
        // be writing even when the leader has exited.
        let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        let _ = child.wait();
    }
    output
}

fn read_output(child: &mut Child, deadline: Instant) -> io::Result<Output> {
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    for fd in stdout
        .iter()
        .map(AsFd::as_fd)
        .chain(stderr.iter().map(AsFd::as_fd))
    {
        fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?;
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    while stdout.is_some() || stderr.is_some() {
        let remaining = time_left(deadline)?;
        let mut pipes: Vec<_> = stdout
            .iter()
            .map(AsFd::as_fd)
            .chain(stderr.iter().map(AsFd::as_fd))
            .map(|fd| PollFd::from_borrowed_fd(fd, PollFlags::IN))
            .collect();
        let timeout = Timespec {
            tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: remaining.subsec_nanos().into(),
        };
        match poll(&mut pipes, Some(&timeout)) {
            Ok(_) => {
                read_pipe(&mut stdout, &mut out)?;
                read_pipe(&mut stderr, &mut err)?;
            }
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Output {
        status: wait_before_deadline(child, deadline)?,
        stdout: out,
        stderr: err,
    })
}

fn wait_before_deadline(child: &mut Child, deadline: Instant) -> io::Result<ExitStatus> {
    loop {
        let remaining = time_left(deadline)?;
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

fn time_left(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "command timed out"))
}

fn read_pipe(pipe: &mut Option<impl io::Read>, output: &mut Vec<u8>) -> io::Result<()> {
    let Some(reader) = pipe else {
        return Ok(());
    };
    let mut buffer = [0; 16 * 1024];
    match reader.read(&mut buffer) {
        Ok(0) => *pipe = None,
        Ok(size) => output.extend_from_slice(&buffer[..size]),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn git_diff_timeout_kills_the_group_even_if_the_leader_exited() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = Command::new("sh");
        command.current_dir(dir.path()).args([
            "-c",
            "sleep 120 & printf '%s %s\\n' \"$$\" \"$!\" > ready.tmp; mv ready.tmp ready",
        ]);
        let mut pids = Vec::new();
        let output = timed_output(&mut command, || {
            let path = dir.path().join("ready");
            until(|| path.is_file());
            pids = std::fs::read_to_string(path)
                .unwrap()
                .split_whitespace()
                .map(|pid| pid.parse::<i32>().unwrap())
                .collect();
            until(|| process_exited(pids[0]));
            Instant::now()
        });
        assert_eq!(output.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let leader = Pid::from_raw(pids[0]).unwrap();
        assert_eq!(rustix::process::test_kill_process(leader), Err(Errno::SRCH));
        until(|| process_exited(pids[1]));
    }

    fn process_exited(pid: i32) -> bool {
        let status = Command::new("ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        !status.status.success()
            || String::from_utf8_lossy(&status.stdout)
                .trim()
                .starts_with('Z')
    }

    fn until(mut ready: impl FnMut() -> bool) {
        let limit = Instant::now() + Duration::from_secs(30);
        while !ready() {
            assert!(
                Instant::now() < limit,
                "process did not reach the expected state"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
