//! As credenciais da instância: o arquivo cifrado no diretório dela, a chave de cifra no keychain
//! ou num arquivo, e as variáveis de ambiente na frente do que está guardado (F19).

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read, Write};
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
        let text = match read_private_key(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(self.refused(error)),
        };
        decode(text.trim())
            .map(|bytes| Some(CipherKey::from_bytes(bytes)))
            .ok_or_else(|| self.refused("o arquivo não tem 64 dígitos hexadecimais"))
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        let parent = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        // O temporário nasce com 0600; o rename não expõe uma chave parcial nem herda o modo antigo.
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| self.refused(error))?;
        writeln!(temporary, "{}", encode(key.as_bytes()))
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|error| self.refused(error))?;
        temporary
            .persist(&self.path)
            .map_err(|error| self.refused(error.error))?;
        Ok(())
    }
}

fn read_private_key(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "restrinja as permissões do arquivo da chave a 0600",
            ));
        }
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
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
