//! O ambiente do login shell da pessoa, de onde sai o ambiente do agente (G06).

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::time;

use crate::Error;
use crate::process::Exit;

/// Marca o começo do ambiente na saída do shell: o que os arquivos de inicialização escrevem antes
/// dela fica de fora.
const MARKER: &str = "__TRAMA_LOGIN_SHELL_ENVIRONMENT__";

/// Quanto o Trama espera o shell montar o ambiente sem a setting `login_shell.timeout` (L179).
pub const DEFAULT_LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(10);

/// O shell da pessoa: o `SHELL` do ambiente de lançamento do Trama, ou `/bin/sh` sem ele.
pub fn user_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .map_or_else(|| PathBuf::from("/bin/sh"), PathBuf::from)
}

/// O ambiente que o login shell `shell` monta, rodado como login e interativo, para ler o que a
/// pessoa configura tanto no perfil quanto no rc.
///
/// Como na referência, o shell começa na pasta da pessoa e volta a ela antes de imprimir o
/// ambiente, para que ferramentas como direnv, asdf e mise ajustem o ambiente ao `cd`.
///
/// É o ambiente do agente: o Trama o passa ao [`AgentCommand`](crate::AgentCommand), mais os
/// extras, e o agente sobe só com ele, sem a chave de API da Anthropic.
pub async fn login_shell_environment(shell: &Path) -> Result<BTreeMap<OsString, OsString>, Error> {
    login_shell_environment_within(shell, DEFAULT_LOGIN_SHELL_TIMEOUT).await
}

/// O [`login_shell_environment`], esperando o shell no máximo `patience`.
pub async fn login_shell_environment_within(
    shell: &Path,
    patience: Duration,
) -> Result<BTreeMap<OsString, OsString>, Error> {
    let failed = |reason: String| Error::LoginShell {
        shell: shell.to_owned(),
        reason,
    };
    let script = format!("cd 2>/dev/null; printf '\\000%s\\000' {MARKER}; exec /usr/bin/env -0");
    let mut command = Command::new(shell);
    if let Some(home) = env::var_os("HOME").filter(|home| !home.is_empty()) {
        command.current_dir(home);
    }
    let output = command
        .args(["-l", "-i", "-c", &script])
        .env_clear()
        .envs(
            ["HOME", "USER", "LOGNAME", "SHELL", "TMPDIR"]
                .into_iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
        )
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = time::timeout(patience, output)
        .await
        .map_err(|_| failed(format!("ele não respondeu em {} s", patience.as_secs())))?
        .map_err(|error| failed(error.to_string()))?;
    if !output.status.success() {
        return Err(failed(format!("ele saiu {}", Exit(output.status))));
    }
    let mut fields = output.stdout.split(|byte| *byte == 0);
    if !fields.any(|field| field == MARKER.as_bytes()) {
        return Err(failed("ele não imprimiu o ambiente".to_owned()));
    }
    Ok(parse(fields))
}

/// As variáveis `NOME=valor` separadas por NUL, como o `env -0` imprime.
fn parse<'a>(environment: impl Iterator<Item = &'a [u8]>) -> BTreeMap<OsString, OsString> {
    environment
        .filter_map(|entry| {
            let equals = entry.iter().position(|byte| *byte == b'=')?;
            let (key, value) = (&entry[..equals], &entry[equals + 1..]);
            (!key.is_empty()).then(|| {
                (
                    OsStr::from_bytes(key).to_owned(),
                    OsStr::from_bytes(value).to_owned(),
                )
            })
        })
        .collect()
}
