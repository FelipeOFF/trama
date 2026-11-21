//! A chave num store do `keyring-core`, o caminho do Linux e do Windows, contra o store em memória
//! do próprio `keyring-core`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use keyring_core::{CredentialStore, Error, mock};

use super::keyring;

fn store() -> Arc<CredentialStore> {
    mock::Store::new().unwrap()
}

/// Faz a próxima chamada do item falhar com `error`, como um store trancado.
fn fail_next(store: &CredentialStore, error: Error) {
    let entry = store.build("Trama", "credentials-key-v1", None).unwrap();
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .unwrap()
        .set_error(error);
}

#[test]
fn a_key_stored_in_the_store_is_loaded_back() {
    let store = store();

    keyring::store(&*store, "Trama", "credentials-key-v1", &[7; 32]).unwrap();

    assert_eq!(
        keyring::load(&*store, "Trama", "credentials-key-v1").unwrap(),
        Some(vec![7; 32])
    );
    assert_eq!(
        keyring::load(&*store, "Trama", "outra-conta").unwrap(),
        None
    );
}

#[test]
fn deleting_removes_the_key_and_deleting_nothing_is_not_an_error() {
    let store = store();
    keyring::store(&*store, "Trama", "credentials-key-v1", &[7; 32]).unwrap();

    keyring::delete(&*store, "Trama", "credentials-key-v1").unwrap();
    keyring::delete(&*store, "Trama", "credentials-key-v1").unwrap();

    assert_eq!(
        keyring::load(&*store, "Trama", "credentials-key-v1").unwrap(),
        None
    );
}

#[test]
fn a_store_that_refuses_gives_its_reason() {
    let store = store();

    fail_next(
        &*store,
        Error::NoStorageAccess("o cofre está trancado".into()),
    );
    let load = keyring::load(&*store, "Trama", "credentials-key-v1").unwrap_err();
    fail_next(
        &*store,
        Error::NoStorageAccess("o cofre está trancado".into()),
    );
    let save = keyring::store(&*store, "Trama", "credentials-key-v1", &[7; 32]).unwrap_err();
    fail_next(
        &*store,
        Error::NoStorageAccess("o cofre está trancado".into()),
    );
    let delete = keyring::delete(&*store, "Trama", "credentials-key-v1").unwrap_err();

    for error in [load, save, delete] {
        assert!(
            error.to_string().contains("o cofre está trancado"),
            "{error}"
        );
    }
}
