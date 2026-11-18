//! As credenciais da instância: o arquivo cifrado no diretório dela, a chave de cifra no keychain
//! ou num arquivo, e as variáveis de ambiente na frente do que está guardado (F19).

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use trama_llm::credentials::{CipherKey, Credentials, KeyError, KeySource, Keychain};

use crate::Instance;
use crate::options::EnvLookup;

/// A variável que aponta um arquivo com a chave de cifra das credenciais, no lugar do keychain:
/// para os sistemas sem keychain e para as instâncias de teste.
pub const KEY_FILE_VAR: &str = "TRAMA_CREDENTIALS_KEY_FILE";

/// As credenciais guardadas no diretório da instância, com as variáveis de `env` na frente e as
/// chaves do CLI do `OpenCode` da pasta `home` no fim.
pub fn for_instance(instance: &Instance, env: &EnvLookup, home: Option<&Path>) -> Credentials {
    let credentials = match env(KEY_FILE_VAR).filter(|path| !path.trim().is_empty()) {
        Some(path) => Credentials::new(instance.dir(), KeyFile::new(path)),
        None => Credentials::new(instance.dir(), Keychain::default()),
    };
    let opencode = home
        .map(trama_llm::credentials::opencode_cli_auth_files_at)
        .unwrap_or_default();
    let lookup = env.clone();
    credentials
        .with_env(move |name| lookup(name))
        .with_opencode_auth_files(opencode)
}

/// A chave de cifra num arquivo, em 64 dígitos hexadecimais, só com permissão do dono.
struct KeyFile {
    path: PathBuf,
}

impl std::fmt::Debug for KeyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // O caminho vem do ambiente, que fica fora do Debug.
        f.write_str("KeyFile(..)")
    }
}

impl KeyFile {
    fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn refused(&self, reason: impl std::fmt::Display) -> KeyError {
        KeyError::new(format!(
            "a chave de cifra em {} não pôde ser usada: {reason}",
            self.path.display()
        ))
    }
}

impl KeySource for KeyFile {
    fn load(&self) -> Result<Option<CipherKey>, KeyError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(self.refused(error)),
        };
        decode(text.trim())
            .map(|bytes| Some(CipherKey::from_bytes(bytes)))
            .ok_or_else(|| self.refused("o arquivo não tem 64 dígitos hexadecimais"))
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&self.path)
            .and_then(|mut file| writeln!(file, "{}", encode(key.as_bytes())))
            .map_err(|error| self.refused(error))
    }
}

fn encode(bytes: &[u8; 32]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

fn decode(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0; 32];
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(bytes)
}
