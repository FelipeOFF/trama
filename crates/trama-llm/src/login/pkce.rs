//! O PKCE (RFC 7636) e o `state` do login pelo navegador.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// O par do PKCE: o verifier fica com o Trama até a troca do code; o challenge vai na página de
/// autorização.
pub struct Pkce {
    pub(crate) verifier: String,
    pub(crate) challenge: String,
}

impl Pkce {
    /// Um verifier novo, de 32 bytes sorteados em base64 sem padding (43 caracteres, todos
    /// aceitos pela RFC), com o challenge S256: o base64 do SHA-256 do verifier.
    pub(crate) fn generate() -> Result<Self, getrandom::Error> {
        let verifier = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Ok(Self {
            verifier,
            challenge,
        })
    }
}

/// Um `state` novo: 16 bytes sorteados, em hex.
pub fn state() -> Result<String, getrandom::Error> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Ok(random::<16>()?
        .iter()
        .flat_map(|byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 15)]),
            ]
        })
        .collect())
}

fn random<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}
