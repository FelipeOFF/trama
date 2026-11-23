//! A chave do host de um ambiente SSH e o `known_hosts` da instância (R08, J06).
//!
//! Cada ambiente procura a chave pelo apelido `trama-<nome>` (o `HostKeyAlias` do `ssh`), e não
//! pelo nome do host: a chave aceita vale para o ambiente, qualquer que seja o caminho que o
//! `~/.ssh/config` da pessoa dê até ele.

use std::fmt;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};

use crate::error::Error;

/// O nome do `known_hosts` da instância, na pasta dos ambientes.
pub const KNOWN_HOSTS: &str = "known_hosts";

/// Uma chave pública de host: o tipo e o blob em base64, como no `known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub kind: String,
    pub blob: String,
}

impl HostKey {
    /// A chave de uma linha do `known_hosts`, como `host ssh-ed25519 AAAA…`; `None` numa linha
    /// vazia, num comentário ou numa linha com marcador (`@revoked`, `@cert-authority`).
    pub fn from_line(line: &str) -> Option<Self> {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('@') {
            return None;
        }
        let mut fields = line.split_whitespace().skip(1);
        let kind = fields.next()?;
        let blob = fields.next()?;
        STANDARD.decode(blob).ok()?;
        Some(Self {
            kind: kind.to_owned(),
            blob: blob.to_owned(),
        })
    }

    /// A impressão digital SHA256, como o `ssh-keygen -l` mostra: `SHA256:` e o hash do blob em
    /// base64 sem o `=` do fim.
    pub fn fingerprint(&self) -> String {
        let blob = STANDARD.decode(&self.blob).unwrap_or_default();
        format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&blob)))
    }

    /// A linha do `known_hosts` da instância para o ambiente.
    pub fn line(&self, environment: &str) -> String {
        format!("{} {} {}", alias(environment), self.kind, self.blob)
    }

    /// Se algum arquivo `known_hosts`, como o `~/.ssh/known_hosts` da pessoa, tem esta chave,
    /// para qualquer host: os hosts podem estar com hash.
    pub fn is_in(&self, known_hosts: &Path) -> bool {
        std::fs::read_to_string(known_hosts).is_ok_and(|text| {
            text.lines()
                .filter_map(Self::from_line)
                .any(|known| known == *self)
        })
    }
}

impl fmt::Display for HostKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind, self.fingerprint())
    }
}

/// O apelido do ambiente no `known_hosts`.
pub fn alias(environment: &str) -> String {
    format!("trama-{environment}")
}

/// Grava o `known_hosts` da instância em `dir`, com a chave aceita de cada ambiente, no lugar do
/// que havia, de uma vez, e devolve o caminho.
pub fn write_known_hosts<'a>(
    dir: &Path,
    accepted: impl IntoIterator<Item = (&'a str, &'a HostKey)>,
) -> Result<PathBuf, Error> {
    let path = dir.join(KNOWN_HOSTS);
    let state = |source: io::Error| Error::State {
        path: path.clone(),
        source,
    };
    crate::transport::private_dir(dir).map_err(state)?;
    let mut text = String::new();
    for (environment, key) in accepted {
        text.push_str(&key.line(environment));
        text.push('\n');
    }
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(state)?;
    staged.write_all(text.as_bytes()).map_err(state)?;
    staged.persist(&path).map_err(|error| state(error.error))?;
    Ok(path)
}
