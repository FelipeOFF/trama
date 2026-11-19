// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::{Decoder, Key};

#[test]
fn control_bytes_become_their_keys_and_the_others_are_dropped() {
    let keys = Decoder::default().keys(b"a\r\n\x7f\x08\x04\x03\x01");

    assert_eq!(
        keys,
        [
            Key::Char('a'),
            Key::Enter,
            Key::Enter,
            Key::Backspace,
            Key::Backspace,
            Key::End,
            Key::Interrupt,
        ]
    );
}

#[test]
fn escape_alone_is_the_key_and_the_sequences_it_opens_are_skipped() {
    let mut decoder = Decoder::default();

    assert_eq!(decoder.keys(b"\x1b"), [Key::Escape]);
    assert_eq!(decoder.keys(b"\x1b[1;5A1"), [Key::Char('1')]);
    assert_eq!(decoder.keys(b"\x1bOP2"), [Key::Char('2')]);
    assert_eq!(decoder.keys(b"\x1bx3\x1b"), [Key::Char('3'), Key::Escape]);
}

#[test]
fn a_character_split_between_reads_arrives_whole_and_invalid_bytes_are_dropped() {
    let mut decoder = Decoder::default();

    assert_eq!(decoder.keys(b"\xc3"), []);
    assert_eq!(decoder.keys(b"\xa3"), [Key::Char('ã')]);
    assert_eq!(decoder.keys(b"\xff\x80b"), [Key::Char('b')]);
}
