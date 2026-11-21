//! A referência `op://cofre/item/campo` de um segredo, resolvida pelo `op read` do 1Password CLI
//! da pessoa na hora do uso (I54). O Trama não fala com o 1Password: a conta e o desbloqueio ficam
//! com o `op` e o app dele.

use std::path::PathBuf;
use std::process::Stdio;

use tokio::process::Command;

use super::{SecretError, SecretName};
use crate::agents::executable;
use crate::options::EnvLookup;

/// O começo de uma referência do 1Password.
pub(super) const SCHEME: &str = "op://";

/// O executável do 1Password CLI no `PATH`.
const PROGRAM: &str = if cfg!(windows) { "op.exe" } else { "op" };

/// Quanto da saída de erro do `op` entra na mensagem.
const SHOWN_ERROR: usize = 500;

/// Se o texto é uma referência do 1Password que vale: `op://cofre/item/campo` ou
/// `op://cofre/item/seção/campo`, com os parâmetros depois de `?`.
pub(super) fn is_reference(text: &str) -> bool {
    let Some(path) = text.strip_prefix(SCHEME) else {
        return false;
    };
    let path = path.split('?').next().unwrap_or_default();
    let segments: Vec<&str> = path.split('/').collect();
    (3..=4).contains(&segments.len()) && segments.iter().all(|segment| !segment.trim().is_empty())
}

/// O valor que o `op read` dá para a referência do segredo, achando o `op` no `PATH` de `env`.
pub(super) async fn read(
    env: &EnvLookup,
    name: &SecretName,
    reference: &str,
) -> Result<String, SecretError> {
    let program = find(env).ok_or_else(|| SecretError::OpMissing { name: name.clone() })?;
    let failed = |message: String| SecretError::OpFailed {
        name: name.clone(),
        message,
    };
    let output = Command::new(program)
        .args(["read", "--no-newline", reference])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| failed(format!("o `op` não rodou: {error}")))?;
    if !output.status.success() {
        let shown = String::from_utf8_lossy(&output.stderr);
        let shown: String = shown.trim().chars().take(SHOWN_ERROR).collect();
        let exit = output.status.code().map_or_else(
            || "foi interrompido".to_owned(),
            |code| format!("saiu com {code}"),
        );
        return Err(failed(if shown.is_empty() {
            exit
        } else {
            format!("{exit}: {shown}")
        }));
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| failed("o valor não é texto UTF-8".to_owned()))?;
    if value.is_empty() {
        return Err(failed("o valor está vazio".to_owned()));
    }
    Ok(value)
}

/// O primeiro `op` executável no `PATH` de `env`.
fn find(env: &EnvLookup) -> Option<PathBuf> {
    let path = env("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(PROGRAM))
        .find(|candidate| executable(candidate))
}
