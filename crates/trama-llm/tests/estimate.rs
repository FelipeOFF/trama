//! A estimativa local dos tokens de entrada de um request, sem falar com o provider.

mod common;

use common::message;
use trama_core::Role;
use trama_llm::Request;

/// A estimativa de um request com uma pergunta de `text`.
fn estimate(text: &str) -> u64 {
    let mut request = Request::new(
        "claude-opus-5-5",
        vec![message(Role::User, "Oi"), message(Role::User, text)],
        8192,
    );
    request.system = Some("Você é o Trama.".to_owned());
    request.estimated_input_tokens()
}

#[test]
fn every_four_bytes_of_the_request_count_as_one_token() {
    let base = estimate("");

    assert_eq!(estimate(&"a".repeat(4000)) - base, 1000);
    // "ã" tem 2 bytes: conta o byte, não o caractere.
    assert_eq!(estimate(&"ã".repeat(2000)) - base, 1000);
}

#[test]
fn the_estimate_grows_in_whole_tokens_one_every_four_bytes() {
    let estimates: Vec<u64> = (0..=8).map(|bytes| estimate(&"a".repeat(bytes))).collect();

    let steps: Vec<u64> = estimates.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(steps.iter().sum::<u64>(), 2, "{estimates:?}");
    assert_eq!(
        steps.iter().filter(|&&step| step == 1).count(),
        2,
        "{estimates:?}"
    );
}
