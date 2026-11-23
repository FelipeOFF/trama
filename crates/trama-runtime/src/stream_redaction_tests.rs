// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use trama_core::{ContentBlock, Reasoning, Redactions};

use super::partial;

const VALUE: &str = "valor-do-cofre-0123456789";

#[test]
fn the_partial_of_a_stopped_reply_has_no_start_of_a_value_in_text_or_plain_reasoning() {
    let redactions = Redactions::new();
    redactions.replace_vault([("API_TOKEN".to_owned(), VALUE.to_owned())]);
    let signed = ContentBlock::Thinking(Reasoning::Anthropic {
        thinking: format!("assinado com {VALUE}"),
        signature: "assinatura".to_owned(),
    });

    let content = partial(
        &redactions,
        vec![
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "pensei em valor-do".to_owned(),
            }),
            signed.clone(),
            ContentBlock::Text {
                text: "parou em valor-do-co".to_owned(),
            },
        ],
    );

    assert_eq!(
        content,
        [
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "pensei em [redacted:API_TOKEN]".to_owned(),
            }),
            signed,
            ContentBlock::Text {
                text: "parou em [redacted:API_TOKEN]".to_owned(),
            },
        ]
    );
}
