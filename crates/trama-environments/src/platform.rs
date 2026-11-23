//! O sistema e a arquitetura de um ambiente, pelo `uname -sm`, e o `trama-remote` deles (J10).

use std::fmt;
use std::path::{Path, PathBuf};

/// O nome do binário do cliente remoto.
pub const BINARY: &str = "trama-remote";

/// O sistema e a arquitetura de um ambiente, nos nomes do Rust: `linux` ou `macos`, e `x86_64` ou
/// `aarch64`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub os: String,
    pub arch: String,
}

impl Platform {
    /// O sistema e a arquitetura da saída do `uname -sm`, como `Linux x86_64` ou `Darwin arm64`.
    pub fn from_uname(uname: &str) -> Option<Self> {
        let mut fields = uname.split_whitespace();
        let os = match fields.next()? {
            "Linux" => "linux".to_owned(),
            "Darwin" => "macos".to_owned(),
            other => other.to_ascii_lowercase(),
        };
        let arch = match fields.next()? {
            "x86_64" | "amd64" => "x86_64".to_owned(),
            "aarch64" | "arm64" => "aarch64".to_owned(),
            other => other.to_ascii_lowercase(),
        };
        Some(Self { os, arch })
    }

    /// O nome do binário desta plataforma, como o script de build o grava:
    /// `trama-remote-linux-x86_64`.
    pub fn binary_name(&self) -> String {
        format!("{BINARY}-{}-{}", self.os, self.arch)
    }

    /// O `trama-remote` desta plataforma em `dir`: o do nome dela, ou, quando ela é a mesma do
    /// Trama local, o `trama-remote` que o `cargo build` deixa ao lado do `trama`.
    pub fn binary(&self, dir: &Path) -> Result<PathBuf, PathBuf> {
        let named = dir.join(self.binary_name());
        if named.is_file() {
            return Ok(named);
        }
        let host = dir.join(BINARY);
        if self.os == std::env::consts::OS && self.arch == std::env::consts::ARCH && host.is_file()
        {
            return Ok(host);
        }
        Err(named)
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.os, self.arch)
    }
}
