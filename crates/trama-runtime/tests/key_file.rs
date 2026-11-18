//! A chave de cifra em arquivo mantém a proteção do segredo também quando o destino já existe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use trama_llm::credentials::{CipherKey, KeySource};
use trama_runtime::KeyFile;

#[test]
fn loading_a_key_refuses_permissions_that_expose_it_to_other_users() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key");
    let keys = KeyFile::new(&path);
    keys.store(&CipherKey::from_bytes([7; 32])).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

    let error = keys.load().unwrap_err().to_string();

    assert!(error.contains("0600"), "{error}");
    assert!(!error.contains(&"07".repeat(32)), "{error}");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(keys.load().unwrap().unwrap().as_bytes(), &[7; 32]);
}

#[test]
fn replacing_a_key_is_private_and_does_not_truncate_the_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key");
    let previous = dir.path().join("previous");
    let keys = KeyFile::new(&path);
    keys.store(&CipherKey::from_bytes([7; 32])).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::hard_link(&path, &previous).unwrap();

    keys.store(&CipherKey::from_bytes([8; 32])).unwrap();

    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(keys.load().unwrap().unwrap().as_bytes(), &[8; 32]);
    assert_eq!(
        fs::read_to_string(previous).unwrap().trim(),
        "07".repeat(32)
    );
}

#[test]
fn a_key_cannot_replace_a_directory_or_be_written_in_a_missing_parent() {
    let dir = tempfile::tempdir().unwrap();
    let key = CipherKey::from_bytes([7; 32]);

    assert!(KeyFile::new(dir.path()).store(&key).is_err());
    assert!(
        KeyFile::new(dir.path().join("missing/key"))
            .store(&key)
            .is_err()
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
