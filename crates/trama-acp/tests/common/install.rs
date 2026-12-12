//! O que os testes de instalação servem e simulam: o registry, os arquivos de release, o Node.js
//! e o npm.

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::xprotect::known_executable;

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

/// Um Node.js falso em `bin/node`: informa `version` no `--version` e, com um script, o lê pelo
/// `sh`, como o Node.js lê o script em JavaScript.
pub fn node(bin: &Path, version: &str) -> PathBuf {
    let node = bin.join("node");
    known_executable(
        &node,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo {version}; exit 0; fi\nexec /bin/sh \"$@\"\n"
        ),
    );
    node
}

/// Um npm falso em `bin/npm`. Grava os argumentos, um por linha, em `bin/npm.args` e o ambiente
/// em `bin/npm.env`, e instala no `--prefix` um pacote do Claude Agent cujo executável roda
/// `launcher`, que fica em `bin/npm.launcher`.
pub fn npm(bin: &Path, launcher: &str) -> PathBuf {
    npm_package(
        bin,
        launcher,
        "@agentclientprotocol/claude-agent-acp",
        &[("claude-agent-acp", "dist/index.js")],
    )
}

/// Um npm falso como [`npm`], que instala o pacote `name` com estes `bins` no `package.json`, cada
/// um com o nome e o script dentro do pacote, todos rodando `launcher`.
pub fn npm_package(bin: &Path, launcher: &str, name: &str, bins: &[(&str, &str)]) -> PathBuf {
    let npm = bin.join("npm");
    std::fs::create_dir_all(bin).unwrap();
    std::fs::write(bin.join("npm.launcher"), launcher).unwrap();
    let package = format!("\"$prefix/node_modules/{name}\"");
    let manifest = json!({
        "name": name,
        "bin": bins
            .iter()
            .map(|(bin, script)| ((*bin).to_owned(), Value::from(*script)))
            .collect::<serde_json::Map<_, _>>(),
    });
    let scripts = bins.iter().fold(String::new(), |mut scripts, (_, script)| {
        let _ = writeln!(scripts, "cp \"$bin/npm.launcher\" {package}/{script}");
        let _ = writeln!(scripts, "chmod 755 {package}/{script}");
        scripts
    });
    known_executable(
        &npm,
        &format!(
            r#"#!/bin/sh
bin="$(dirname "$0")"
printf '%s\n' "$@" > "$bin/npm.args"
env > "$bin/npm.env"
prefix=''
while [ $# -gt 0 ]; do
  if [ "$1" = --prefix ]; then prefix="$2"; fi
  shift
done
mkdir -p {package}/dist
printf '%s' '{manifest}' > {package}/package.json
{scripts}"#,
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
