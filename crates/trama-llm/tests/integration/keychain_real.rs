//! A chave de cifra no keychain real do macOS. Desligado por padrão: grava um item no keychain da
//! pessoa (e o apaga no fim).
//!
//! ```sh
//! cargo test -p trama-llm --test integration -- --ignored keychain_real::
//! ```

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
#![cfg(target_os = "macos")]

use std::time::{SystemTime, UNIX_EPOCH};

use trama_llm::credentials::{Credential, Credentials, Keychain, ProviderId};

#[test]
#[ignore = "grava um item no keychain real; rode com --ignored"]
fn the_real_keychain_keeps_the_key_between_sessions() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let keychain = Keychain::new("Trama (teste)", format!("credentials-key-test-{stamp}"));
    let dir = tempfile::tempdir().unwrap();

    let saved = Credentials::new(dir.path(), keychain.clone()).set(
        &ProviderId::Anthropic,
        Credential::api_key("sk-ant-keychain"),
    );
    let read = Credentials::new(dir.path(), keychain.clone()).get(&ProviderId::Anthropic);
    keychain.delete().unwrap();
    let after_delete = Credentials::new(dir.path(), keychain).get(&ProviderId::Anthropic);

    saved.unwrap();
    assert_eq!(read.unwrap(), Some(Credential::api_key("sk-ant-keychain")));
    assert!(after_delete.is_err(), "{after_delete:?}");
}
