// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

#[test]
fn new_ids_are_random_v4() {
    let first = DatabaseId::new();
    let second = DatabaseId::new();
    assert_ne!(first, second);
    assert_eq!(first.as_bytes()[6] >> 4, 4, "nibble de versão");
    assert_eq!(first.as_bytes()[8] >> 6, 0b10, "variante RFC 4122");
}

#[test]
fn bytes_round_trip_with_sixteen_bytes() {
    let id = DatabaseId::new();
    assert_eq!(id.as_bytes().len(), 16);
    assert_eq!(DatabaseId::from_bytes(id.as_bytes()), Ok(id));
}

#[test]
fn text_is_hyphenated_lowercase_and_round_trips() {
    let id = DatabaseId::new();
    let text = id.to_string();
    assert_eq!(text.len(), 36);
    assert_eq!(text, text.to_lowercase());
    assert_eq!(text.matches('-').count(), 4);
    assert_eq!(text.parse::<DatabaseId>(), Ok(id));
}

#[test]
fn wrong_length_is_refused() {
    assert_eq!(DatabaseId::from_bytes(&[0; 15]), Err(IdError::Length(15)));
    assert_eq!(DatabaseId::from_bytes(&[0; 17]), Err(IdError::Length(17)));
}

#[test]
fn other_versions_are_refused() {
    let v1_like = *Uuid::new_v4().as_bytes();
    let mut bytes = v1_like;
    bytes[6] = (bytes[6] & 0x0f) | 0x10;
    assert_eq!(DatabaseId::from_bytes(&bytes), Err(IdError::Version(1)));
    assert!(matches!(
        "00000000-0000-0000-0000-000000000000".parse::<DatabaseId>(),
        Err(IdError::Version(0))
    ));
    assert!(matches!(
        "not-an-id".parse::<DatabaseId>(),
        Err(IdError::Parse(_))
    ));
}
