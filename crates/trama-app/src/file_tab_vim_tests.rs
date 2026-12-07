// Assertions fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{Command, command, next_match};

#[test]
fn the_command_line_reads_as_vim() {
    for line in ["", "w", ":w", " write ", "w!"] {
        assert_eq!(command(line), Command::Nothing, "{line:?}");
    }
    for line in ["q", "q!", "quit", "wq", "wq!", "x", "xit", "exit", ":q"] {
        assert_eq!(command(line), Command::Close, "{line:?}");
    }
    assert_eq!(command("12"), Command::Line(12));
    assert_eq!(command(":1"), Command::Line(1));
    for line in ["qa", "e other.txt", "-3", "w file"] {
        assert_eq!(command(line), Command::Unknown, "{line:?}");
    }
}

#[test]
fn the_next_match_goes_around_the_ends() {
    let matches = [0..3, 8..11, 12..15];
    assert_eq!(next_match(&matches, 0, false), Some(1));
    assert_eq!(next_match(&matches, 12, false), Some(0));
    assert_eq!(next_match(&matches, 8, true), Some(0));
    assert_eq!(next_match(&matches, 0, true), Some(2));
    assert_eq!(next_match(&[], 0, false), None);
}
