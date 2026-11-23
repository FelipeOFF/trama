//! O envio do `trama-remote` ao ambiente (J09, J10, J12), por um bootstrap POSIX mínimo: o
//! `uname -sm`, o hash do binário que já está lá, e, quando falta ou não bate, a pasta
//! `~/.trama-remote/<versão>/` em `0700`, o binário num arquivo temporário, o SHA-256 dele
//! conferido e a troca pelo `rename`. Depois disso, tudo passa pelo cliente.

use std::fmt::Write as _;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::error::Error;
use crate::platform::{BINARY, Platform};
use crate::shell::quote;
use crate::transport::{Target, Transport};

/// A função do shell que imprime o SHA-256 de um arquivo, pela ferramenta que houver.
const HASH: &str = "h() { sha256sum \"$1\" 2>/dev/null || shasum -a 256 \"$1\" 2>/dev/null || \
                    openssl dgst -sha256 -r \"$1\" 2>/dev/null; }";

/// O `trama-remote` instalado no ambiente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// O sistema e a arquitetura do ambiente.
    pub platform: Platform,
    /// O caminho do binário do lado de lá.
    pub path: String,
    /// A pasta home do lado de lá.
    pub home: String,
    /// O SHA-256 do binário.
    pub sha256: String,
    /// Se o binário foi enviado agora.
    pub uploaded: bool,
}

/// O SHA-256 de um arquivo local, em hexadecimal minúsculo.
pub fn local_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Confere o `trama-remote` da `version` no ambiente e o envia quando falta ou quando o hash não é
/// o do binário da plataforma do ambiente em `binaries`.
pub async fn install(
    transport: &Transport,
    binaries: &Path,
    version: &str,
) -> Result<Installed, Error> {
    let dir = format!(".trama-remote/{version}");
    let marker = marker();
    let probe = format!(
        "{HASH}\nprintf '%s\\n' {begin}\nuname -sm\nprintf '%s\\n' \"$HOME\"\nf=\"$HOME\"/{dir}/{BINARY}\nif \
         [ -f \"$f\" ]; then h \"$f\" | cut -d' ' -f1; else echo; fi\nprintf '%s\\n' {end}\nfor p in \
         \"$HOME\"/.trama-remote \"$HOME\"/{dir}; do if [ -d \"$p\" ]; then chmod 700 \"$p\" 2>/dev/null; \
         fi; done\n",
        dir = quote(&dir),
        begin = quote(&format!("{marker}-begin")),
        end = quote(&format!("{marker}-end")),
    );
    let probed = transport
        .run("a conferência do trama-remote", &probe, None)
        .await?;
    let mut lines = between(&probed, &marker).into_iter();
    let uname = lines.next().unwrap_or_default();
    let home = lines.next().unwrap_or_default().to_owned();
    let present = lines.next().map(str::trim).unwrap_or_default().to_owned();
    let platform = Platform::from_uname(uname).ok_or_else(|| Error::Failed {
        name: transport.name().to_owned(),
        what: "o `uname -sm`".to_owned(),
        detail: format!("a saída não diz o sistema e a arquitetura: {uname:?}"),
    })?;
    let local = platform
        .binary(binaries)
        .map_err(|path| Error::MissingBinary {
            name: transport.name().to_owned(),
            os: platform.os.clone(),
            arch: platform.arch.clone(),
            path,
        })?;
    let bytes = tokio::fs::read(&local)
        .await
        .map_err(|source| Error::LocalBinary {
            path: local.clone(),
            source,
        })?;
    let sha256 = local_sha256(&bytes);
    let path = format!("{home}/{dir}/{BINARY}");
    let mut installed = Installed {
        platform,
        path,
        home,
        sha256,
        uploaded: false,
    };
    if present != installed.sha256 {
        upload(transport, &installed, &dir, &local, bytes).await?;
        installed.uploaded = true;
    }
    Ok(installed)
}

/// Um marcador que nenhuma saída do login adivinha: o probe imprime o que interessa entre o
/// começo e o fim dele, e um `~/.ssh/rc` ou um login que escreve no stdout fica de fora.
fn marker() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let seed = format!("{}-{nanos}", std::process::id());
    format!("trama-probe-{}", &local_sha256(seed.as_bytes())[..24])
}

/// As linhas da saída entre o começo e o fim do marcador; nenhuma sem os dois.
fn between<'a>(output: &'a str, marker: &str) -> Vec<&'a str> {
    let begin = format!("{marker}-begin");
    let end = format!("{marker}-end");
    let mut lines = output.lines().skip_while(|line| line.trim() != begin);
    if lines.next().is_none() {
        return Vec::new();
    }
    let inside: Vec<&str> = lines
        .by_ref()
        .take_while(|line| line.trim() != end)
        .collect();
    inside
}

/// Envia o binário: pela entrada do comando no SSH e no devcontainer, pelo `cp` num container.
async fn upload(
    transport: &Transport,
    installed: &Installed,
    dir: &str,
    local: &Path,
    bytes: Vec<u8>,
) -> Result<(), Error> {
    let prepare = format!(
        "set -e\numask 077\nr=\"$HOME\"/.trama-remote\nd=\"$HOME\"/{}\nmkdir -p \"$d\"\nchmod 700 \
         \"$r\" \"$d\"\n",
        quote(dir)
    );
    let finish = format!(
        "{HASH}\ns=$(h \"$t\" | cut -d' ' -f1)\nif [ \"$s\" != {} ]; then rm -f \"$t\"; echo \"o \
         SHA-256 do binário enviado é $s\" >&2; exit 3; fi\nchmod 700 \"$t\"\nmv -f \"$t\" \
         \"$d\"/{BINARY}\n",
        quote(&installed.sha256)
    );
    let what = "o envio do trama-remote";
    if let Target::Docker { .. } = transport.target() {
        let temp = format!("{}/{dir}/.{BINARY}.{}", installed.home, std::process::id());
        transport.run(what, &prepare, None).await?;
        transport.copy(local, &temp).await?;
        let script = format!("{prepare}t={}\n{finish}", quote(&temp));
        transport.run(what, &script, None).await?;
    } else {
        let script = format!("{prepare}t=\"$d\"/.{BINARY}.$$\ncat > \"$t\"\n{finish}");
        transport.run(what, &script, Some(bytes)).await?;
    }
    Ok(())
}
