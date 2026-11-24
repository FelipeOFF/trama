//! O pedido de confirmação da tool `merge_checkout`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::ConfirmationPrompt;

#[tokio::test]
async fn a_confirmation_answers_once_and_a_dropped_one_refuses() {
    let (prompt, answer) = ConfirmationPrompt::new("merge_checkout", "mesclar?".to_owned());
    let copy = prompt.clone();
    assert_eq!(prompt, copy);
    assert!(prompt.is_pending());
    assert!(copy.answer(true));
    assert!(!prompt.is_pending());
    assert!(!prompt.answer(false));
    assert!(answer.await.unwrap());

    let (prompt, answer) = ConfirmationPrompt::new("merge_checkout", "mesclar?".to_owned());
    drop(prompt);
    assert!(!answer.await.unwrap());
}
