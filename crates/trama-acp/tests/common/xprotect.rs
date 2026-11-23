//! Scripts de teste que não esperam a varredura do `XProtect`.
//!
//! No macOS, a primeira execução de um arquivo executável novo espera a varredura do `XProtect`:
//! cerca de 0,5 s por arquivo, e mais sob carga. Um teste que grava um script e o executa paga a
//! varredura a cada execução da suíte. Há duas saídas:
//!
//! - quando o teste escolhe o comando, como o de um hook, [`bash`] dá o comando que lê o script
//!   pelo bash, que já é conhecido, em vez de executá-lo;
//! - quando o Trama monta o comando e acha o executável pelo caminho, como o agente ACP ou o `op`,
//!   [`known_executable`] grava o script uma vez só num arquivo de `target/` com o nome tirado do
//!   conteúdo, que só a primeira execução varre, e o caminho que o teste dá ao Trama é um symlink
//!   para ele. O script se acha pelo `$0`, que é o caminho do symlink.
//!
//! Os testes dos crates `trama-acp`, `trama-cli`, `trama-remote` e `trama-runtime` incluem este
//! arquivo pelo caminho.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Faz de `path` um executável com este texto, um symlink para a cópia conhecida do texto. A cópia
/// é só de leitura: um teste que escrevesse por `path` mudaria o executável dos outros, e para
/// trocar o texto ele apaga `path` e chama esta função de novo.
pub fn known_executable(path: &Path, text: &str) {
    let known = known_copy(text);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    std::os::unix::fs::symlink(known, path).unwrap();
}

/// O arquivo de `target/` com este texto, criado se ainda não existe.
fn known_copy(text: &str) -> PathBuf {
    // O executável do teste fica em `target/<perfil>/deps/`.
    let exe = std::env::current_exe().unwrap();
    let dir = exe
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("known-executables");
    fs::create_dir_all(&dir).unwrap();
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let known = dir.join(format!("{:016x}", hasher.finish()));
    if !known.exists() {
        let staged = tempfile::NamedTempFile::new_in(&dir).unwrap();
        fs::write(staged.path(), text).unwrap();
        fs::set_permissions(staged.path(), fs::Permissions::from_mode(0o555)).unwrap();
        // Outro processo da suíte pode criar o mesmo arquivo ao mesmo tempo, com o mesmo texto.
        if let Err(error) = staged.persist_noclobber(&known) {
            assert_eq!(error.error.kind(), ErrorKind::AlreadyExists, "{error}");
        }
    }
    assert_eq!(
        fs::read_to_string(&known).unwrap(),
        text,
        "{} tem outro texto",
        known.display()
    );
    known
}

/// O script que sobe o agente falso `binary` com os roteiros da pasta onde o symlink dele está:
/// o mesmo texto para todo agente, para [`known_executable`].
pub fn fake_agent_launcher(binary: &Path) -> String {
    format!(
        "#!/bin/sh\nexec '{}' \"$(dirname \"$0\")\" \"$@\"\n",
        binary.display()
    )
}

/// O comando que roda o script `path` pelo bash, sem executar o arquivo.
pub fn bash(path: &Path) -> String {
    format!("bash '{}'", path.display())
}
