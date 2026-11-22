//! O SHA-256 do próprio executável, que o Trama confere antes de usar o cliente (J12).

use std::fmt::Write as _;
use std::io;

use sha2::{Digest, Sha256};

/// O SHA-256 do executável que está rodando, em hexadecimal minúsculo.
pub fn sha256() -> io::Result<String> {
    let bytes = std::fs::read(std::env::current_exe()?)?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}
