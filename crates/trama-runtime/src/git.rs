//! O executor do git do runtime, o único: o checkout isolado (ADR 0008) e as edições externas
//! (K25) rodam o git por ele, com a mesma política de ambiente.
//!
//! O git roda com o ambiente do processo, sem as credenciais dos providers nem as variáveis
//! `GIT_*` que um hook do git em volta do Trama deixaria (como o `GIT_DIR`, que escolheria outro
//! repositório), com a pasta home dada, sem pedir senha e sem pegar locks opcionais do índice.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use trama_llm::credentials::credential_env_vars;

/// O que um comando do git devolveu.
#[derive(Debug, Clone)]
pub struct Ran {
    pub success: bool,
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

/// Roda o git em `dir`. Um git que nem sobe vira uma falha com o motivo.
pub fn run(env: &[(OsString, OsString)], dir: &Path, args: &[&str]) -> Ran {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) => Ran {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(error) => Ran {
            success: false,
            stdout: String::new(),
            stderr: format!("o git não rodou: {error}"),
        },
    }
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
    let spawned = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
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
