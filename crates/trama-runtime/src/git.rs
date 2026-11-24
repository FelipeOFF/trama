//! O executor do git do runtime, o único: o checkout isolado (ADR 0008) e as edições externas
//! (K25) rodam o git por ele, com a mesma política de ambiente.
//!
//! O git roda com o ambiente do processo, sem as credenciais dos providers nem as variáveis
//! `GIT_*` que um hook do git em volta do Trama deixaria (como o `GIT_DIR`, que escolheria outro
//! repositório), com a pasta home dada, sem pedir senha e sem pegar locks opcionais do índice.

use std::ffi::OsString;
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
