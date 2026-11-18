//! O PKCE (RFC 7636) e o `state` do login pelo navegador.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// O par do PKCE: o verifier fica com o Trama até a troca do code; o challenge vai na página de
/// autorização.
pub(crate) struct Pkce {
    pub(crate) verifier: String,
    pub(crate) challenge: String,
}

impl Pkce {
    /// Um verifier novo, de 32 bytes sorteados em base64 sem padding (43 caracteres, todos
    /// aceitos pela RFC), com o challenge S256: o base64 do SHA-256 do verifier.
    pub(crate) fn generate() -> Self {
        let verifier = URL_SAFE_NO_PAD.encode(random::<32>());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Pkce {
            verifier,
            challenge,
        }
    }
}

/// Um `state` novo: 16 bytes sorteados, em hex.
pub(crate) fn state() -> String {
    random::<16>()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("o sistema sorteia bytes aleatórios");
    bytes
}
