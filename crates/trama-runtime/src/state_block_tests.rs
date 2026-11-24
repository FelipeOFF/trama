//! A decisão de mandar um bloco de estado e o texto dele.

use super::{Sending, StateBlock};

#[test]
fn the_block_closes_with_the_phrase_that_supersedes_the_earlier_ones() {
    assert_eq!(
        StateBlock("demo").wrap("Linha.\n"),
        "<demo>\nLinha.\nThis notice supersedes earlier demo notices.\n</demo>"
    );
}

#[test]
fn a_block_goes_when_it_changes_and_comes_back_after_a_compaction_while_alive() {
    let first = Sending::decide(None, "a", true, (false, true));
    assert!(first.changed && first.send());
    assert!(!Sending::decide(None, "a", false, (false, true)).send());
    assert!(!Sending::decide(Some("a"), "a", true, (false, true)).send());
    let resent = Sending::decide(Some("a"), "a", true, (true, true));
    assert!(!resent.changed && resent.resend);
    assert!(!Sending::decide(Some("a"), "a", true, (true, false)).send());
    assert!(Sending::decide(Some("a"), "b", false, (false, false)).changed);
}
