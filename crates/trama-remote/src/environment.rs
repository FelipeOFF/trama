//! O ambiente dos comandos (J29): nada do processo do Trama local. Num ambiente SSH, o de login,
//! lido uma vez por `$SHELL -lc env`; se ele não se lê, o da sessão, com um aviso. Num container,
//! o do container, que é o da sessão. Por cima entram as variáveis da tool do terminal e depois as
//! de `environments.<nome>.env`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use trama_remote_protocol::{CommandEnvironment, EnvironmentKind};
use trama_tools::terminal::ENVIRONMENT;

/// Quanto o shell de login tem para imprimir o ambiente quando o `initialize` não diz: um perfil
/// que espera uma tecla não prende o `initialize`. O Trama local manda o
/// `environments.<nome>.login_timeout`, que tem o mesmo padrão.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

/// As variáveis da sessão que o shell de login recebe, como as que um login dá: o resto do
/// ambiente vem dos perfis que ele lê, e não de quem subiu o cliente.
const LOGIN_BASE: [&str; 6] = ["HOME", "USER", "LOGNAME", "SHELL", "PATH", "LANG"];

/// O ambiente inteiro dos comandos, de onde ele veio e o aviso de uma queda no da sessão.
pub struct Resolved {
    pub vars: Vec<(OsString, OsString)>,
    pub source: CommandEnvironment,
    pub warning: Option<String>,
}

// As variáveis podem guardar segredos do login: o Debug mostra só os nomes.
impl std::fmt::Debug for Resolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let vars: Vec<&OsString> = self.vars.iter().map(|(name, _)| name).collect();
        f.debug_struct("Resolved")
            .field("vars", &vars)
            .field("source", &self.source)
            .field("warning", &self.warning)
            .finish()
    }
}

/// O ambiente dos comandos do ambiente desse tipo, com as variáveis de `environments.<nome>.env`
/// por cima. O shell de login tem `timeout` para imprimir o ambiente.
pub async fn resolve(
    kind: EnvironmentKind,
    session: &[(OsString, OsString)],
    extra: &BTreeMap<String, String>,
    timeout: Duration,
) -> Resolved {
    let (base, source, warning) = match kind {
        EnvironmentKind::Container => (session.to_vec(), CommandEnvironment::Container, None),
        EnvironmentKind::Ssh => match login(session, timeout).await {
            Ok(vars) => (vars, CommandEnvironment::Login, None),
            Err(reason) => (
                session.to_vec(),
                CommandEnvironment::Session,
                Some(format!(
                    "o ambiente de login não se leu ({reason}); os comandos usam o ambiente da \
                     sessão"
                )),
            ),
        },
    };
    let mut vars: BTreeMap<OsString, OsString> = base.into_iter().collect();
    for (name, value) in ENVIRONMENT {
        vars.insert(name.into(), value.into());
    }
    for (name, value) in extra {
        vars.insert(name.into(), value.into());
    }
    Resolved {
        vars: vars.into_iter().collect(),
        source,
        warning,
    }
}

/// O ambiente que `$SHELL -lc env` imprime, ou por que ele não se leu.
async fn login(
    session: &[(OsString, OsString)],
    timeout: Duration,
) -> Result<Vec<(OsString, OsString)>, String> {
    let shell = lookup(session, "SHELL")
        .filter(|shell| !shell.is_empty())
        .ok_or("o `$SHELL` da sessão não está definido")?;
    let shown = shell.to_string_lossy().into_owned();
    let base = session.iter().filter(|(name, _)| login_base(name)).cloned();
    let mut command = Command::new(shell);
    command
        .args(["-lc", "env"])
        .env_clear()
        .envs(base)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(home) = lookup(session, "HOME") {
        command.current_dir(home);
    }
    let output = tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| format!("`{shown} -lc env` não terminou em {} s", timeout.as_secs()))?
        .map_err(|error| format!("`{shown} -lc env` não rodou: {error}"))?;
    if !output.status.success() {
        return Err(format!("`{shown} -lc env` saiu com {}", output.status));
    }
    let vars = parse(&output.stdout);
    if vars.is_empty() {
        return Err(format!("`{shown} -lc env` não imprimiu nenhuma variável"));
    }
    Ok(vars)
}

fn login_base(name: &OsStr) -> bool {
    LOGIN_BASE.iter().any(|base| name == OsStr::new(base)) || name.as_bytes().starts_with(b"LC_")
}

/// O valor da variável no ambiente.
pub fn lookup<'a>(vars: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    vars.iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_os_str())
}

/// As variáveis da saída do `env`, uma por linha. Uma linha que não começa com um nome e um `=`
/// continua o valor da anterior, como num valor com quebra de linha; antes da primeira variável,
/// ela fica de fora, como o que um perfil imprime.
fn parse(output: &[u8]) -> Vec<(OsString, OsString)> {
    let mut vars: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for line in output.split(|&byte| byte == b'\n') {
        match assignment(line) {
            Some((name, value)) => vars.push((name.to_vec(), value.to_vec())),
            None => {
                if let Some((_, value)) = vars.last_mut() {
                    value.push(b'\n');
                    value.extend_from_slice(line);
                }
            }
        }
    }
    // O `\n` que termina a saída não é parte do último valor.
    if let Some((_, value)) = vars.last_mut()
        && value.ends_with(b"\n")
    {
        value.pop();
    }
    vars.into_iter()
        .map(|(name, value)| {
            (
                OsStr::from_bytes(&name).to_owned(),
                OsStr::from_bytes(&value).to_owned(),
            )
        })
        .collect()
}

/// O nome e o valor de uma linha `NOME=valor`, com o nome de uma variável de shell.
fn assignment(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let equals = line.iter().position(|&byte| byte == b'=')?;
    let (name, value) = (&line[..equals], &line[equals + 1..]);
    let first = *name.first()?;
    let valid = (first.is_ascii_alphabetic() || first == b'_')
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    valid.then_some((name, value))
}

#[cfg(test)]
mod debug_tests {
    use super::Resolved;

    #[test]
    fn the_debug_of_the_command_environment_shows_the_names_without_the_values() {
        let resolved = Resolved {
            vars: vec![("API_TOKEN".into(), "valor-do-login-123".into())],
            source: trama_remote_protocol::CommandEnvironment::Login,
            warning: None,
        };

        let shown = format!("{resolved:?}");

        assert!(shown.contains("API_TOKEN"), "{shown}");
        assert!(!shown.contains("valor-do-login-123"), "{shown}");
    }
}
