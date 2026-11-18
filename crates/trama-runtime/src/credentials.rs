//! As credenciais da instância: o arquivo cifrado no diretório dela, a chave de cifra no keychain
//! ou num arquivo, e as variáveis de ambiente na frente do que está guardado (F19).

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use trama_llm::credentials::{
    CipherKey, Credentials, KeyError, KeySource, Keychain, opencode_cli_auth_files_in,
};

use crate::Instance;
use crate::options::{EnvLookup, SharedKeys};

/// A variável que aponta um arquivo com a chave de cifra das credenciais no lugar do keychain.
///
/// Serve aos sistemas sem keychain e às instâncias de teste. As [`crate::Options`] padrão a leem
/// do ambiente do processo.
pub const KEY_FILE_VAR: &str = "TRAMA_CREDENTIALS_KEY_FILE";

/// A fonte da chave das credenciais do processo: o arquivo de [`KEY_FILE_VAR`], quando a variável
/// está definida, senão o keychain.
pub fn process_keys() -> SharedKeys {
    match std::env::var(KEY_FILE_VAR) {
        Ok(path) if !path.trim().is_empty() => SharedKeys::new(KeyFile::new(path)),
        _ => SharedKeys::new(Keychain::default()),
    }
}

/// As credenciais guardadas no diretório da instância, cifradas com a chave de `keys`, com as
/// variáveis de `env` na frente e as chaves que o CLI do `OpenCode` guarda em `home` no fim.
pub fn for_instance(
    instance: &Instance,
    env: &EnvLookup,
    keys: SharedKeys,
    home: Option<&Path>,
) -> Credentials {
    let opencode = home.map(opencode_cli_auth_files_in).unwrap_or_default();
    let lookup = env.clone();
    Credentials::new(instance.dir(), keys)
        .with_env(move |name| lookup(name))
        .with_opencode_auth_files(opencode)
}

/// A chave de cifra das credenciais num arquivo, em 64 dígitos hexadecimais, só com permissão do
/// dono. O arquivo nasce na primeira credencial guardada.
pub struct KeyFile {
    path: PathBuf,
}

impl std::fmt::Debug for KeyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // O caminho vem do ambiente, que fica fora do Debug.
        f.write_str("KeyFile(..)")
    }
}

impl KeyFile {
    /// A chave no arquivo em `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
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
