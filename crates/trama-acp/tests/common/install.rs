//! O que os testes de instalação servem e simulam: o registry, os arquivos de release, o Node.js
//! e o npm.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// O caminho das releases no servidor de teste, que faz as vezes do GitHub.
pub const RELEASES: &str = "/agentclientprotocol/claude-agent-acp/releases/download/";

/// O caminho do registry no servidor de teste.
pub const REGISTRY: &str = "/registry/v1/latest/registry.json";

/// Um arquivo dentro de um `.zip` ou `.tar.gz`: caminho, conteúdo e permissões.
pub type Entry<'a> = (&'a str, &'a [u8], u32);

/// Um `.zip` com estes arquivos.
pub fn zip(entries: &[Entry]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (path, bytes, mode) in entries {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(*mode);
        writer.start_file(*path, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Um `.tar.gz` com estes arquivos.
pub fn tar_gz(entries: &[Entry]) -> Vec<u8> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(gzip);
    for (path, bytes, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(*mode);
        header.set_cksum();
        builder.append_data(&mut header, path, *bytes).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// O SHA-256 em hex minúsculo, como o registry dá.
pub fn sha256(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut digest = String::new();
    for byte in Sha256::digest(bytes) {
        write!(digest, "{byte:02x}").unwrap();
    }
    digest
}

/// O registry com o Claude Agent `version` e as distribuições dadas, entre outros agentes.
pub fn registry(version: &str, distribution: Value) -> Value {
    json!({
        "version": "1.0.0",
        "agents": [
            {"id": "other-acp", "name": "Outro", "version": "9.9.9", "distribution": {}},
            {
                "id": "claude-acp",
                "name": "Claude Agent",
                "version": version,
                "distribution": distribution,
            },
        ],
    })
}

/// A distribuição `binary` de uma plataforma.
pub fn binary(platform: &str, archive: &str, cmd: &str, sha256: &str) -> Value {
    json!({platform: {"archive": archive, "cmd": cmd, "sha256": sha256}})
}

/// A distribuição `npx` do pacote certo nesta versão.
pub fn npx(version: &str) -> Value {
    json!({"package": format!("@agentclientprotocol/claude-agent-acp@{version}")})
}

/// Escreve um executável.
pub fn executable(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Um Node.js falso em `bin/node`: informa `version` no `--version` e, com um script, o roda
/// como executável.
pub fn node(bin: &Path, version: &str) -> PathBuf {
    let node = bin.join("node");
    executable(
        &node,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo {version}; exit 0; fi\nexec \"$@\"\n"
        ),
    );
    node
}

/// Um npm falso em `bin/npm`. Grava os argumentos, um por linha, em `bin/npm.args` e o ambiente
/// em `bin/npm.env`, e instala no `--prefix` um pacote do Claude Agent cujo executável roda
/// `launcher`.
pub fn npm(bin: &Path, launcher: &str) -> PathBuf {
    let npm = bin.join("npm");
    let package = "\"$prefix/node_modules/@agentclientprotocol/claude-agent-acp\"";
    executable(
        &npm,
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > '{bin}/npm.args'
env > '{bin}/npm.env'
prefix=''
while [ $# -gt 0 ]; do
  if [ "$1" = --prefix ]; then prefix="$2"; fi
  shift
done
mkdir -p {package}/dist
printf '%s' '{{"name":"@agentclientprotocol/claude-agent-acp","bin":{{"claude-agent-acp":"dist/index.js"}}}}' > {package}/package.json
cat > {package}/dist/index.js <<'LAUNCHER'
{launcher}LAUNCHER
chmod 755 {package}/dist/index.js
"#,
            bin = bin.display(),
        ),
    );
    npm
}

/// As linhas de um arquivo gravado por um executável falso.
pub fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}
