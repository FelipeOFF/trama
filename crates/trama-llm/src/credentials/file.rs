//! O formato do arquivo cifrado.
//!
//! O arquivo é `versão (1 byte) ‖ nonce (24 bytes) ‖ texto cifrado com a tag`, em
//! XChaCha20-Poly1305. O nonce é sorteado a cada gravação; o dado associado amarra o texto
//! cifrado a este formato e ao que o arquivo guarda, para o arquivo das credenciais não abrir no
//! lugar do cofre de segredos.

use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use super::{CipherKey, KeyError};

/// A versão do formato que esta build grava.
const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;

/// Por que um arquivo não abre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenError {
    /// O arquivo é de outro formato, de uma versão mais nova do Trama.
    UnsupportedVersion(u8),
    /// O texto cifrado não confere com a chave: outra chave, ou o arquivo foi alterado.
    Undecryptable,
}

/// Cifra o documento com uma chave e um nonce novo, amarrado ao dado associado `aad`.
pub(super) fn seal(key: &CipherKey, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, KeyError> {
    let nonce = XNonce::try_generate()
        .map_err(|error| KeyError::new(format!("não foi possível sortear o nonce: {error}")))?;
    let ciphertext = cipher(key)
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|error| KeyError::new(format!("não foi possível cifrar o arquivo: {error}")))?;
    let mut sealed = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
    sealed.push(VERSION);
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

/// Um arquivo lido do disco, com a versão já conferida.
pub(super) struct Sealed<'a> {
    nonce: &'a [u8],
    ciphertext: &'a [u8],
}

impl<'a> Sealed<'a> {
    /// Confere a versão e separa o nonce do texto cifrado, sem precisar da chave.
    pub(super) fn parse(bytes: &'a [u8]) -> Result<Self, OpenError> {
        let (&version, rest) = bytes.split_first().ok_or(OpenError::Undecryptable)?;
        if version > VERSION {
            return Err(OpenError::UnsupportedVersion(version));
        }
        if version != VERSION {
            return Err(OpenError::Undecryptable);
        }
        let (nonce, ciphertext) = rest
            .split_at_checked(NONCE_LEN)
            .ok_or(OpenError::Undecryptable)?;
        Ok(Sealed { nonce, ciphertext })
    }

    /// Decifra o que [`seal`] gravou com o mesmo dado associado.
    pub(super) fn open(
        &self,
        key: &CipherKey,
        aad: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, OpenError> {
        let nonce = XNonce::try_from(self.nonce).map_err(|_| OpenError::Undecryptable)?;
        cipher(key)
            .decrypt(
                &nonce,
                Payload {
                    msg: self.ciphertext,
                    aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| OpenError::Undecryptable)
    }
}

fn cipher(key: &CipherKey) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(key.as_bytes().into())
}
