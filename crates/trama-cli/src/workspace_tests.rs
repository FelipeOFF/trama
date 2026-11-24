// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::member;

#[test]
fn a_member_parses_alias_and_path() {
    let (alias, path) = member("trama=./Projects/trama").unwrap();
    assert_eq!(alias, "trama");
    assert!(path.is_absolute(), "{path:?}");
}

#[test]
fn an_alias_outside_the_schema_pattern_is_refused() {
    for text in ["a/b=/tmp", ".api=/tmp", "-api=/tmp", "a b=/tmp", "=x"] {
        assert!(member(text).is_err(), "{text}");
    }
}
