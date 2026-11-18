// Testes ficam fora da cobertura; falhas de asserção encerram o teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

#[test]
fn estimate_charges_words_digits_and_symbols_separately() {
    assert_eq!(estimate_tokens(""), 0);
    assert_eq!(estimate_tokens("hello world"), 2);
    assert_eq!(estimate_tokens("internationalization"), 4);
    assert_eq!(estimate_tokens("12345678"), 4);
    // Cada metade de um par substituto é um símbolo, como no regex sem `u` da lib.
    assert_eq!(estimate_tokens("😀"), 2);
}

#[test]
fn a_cut_through_a_surrogate_pair_leaves_a_replacement_in_strings_only() {
    assert_eq!(truncate("😀😀😀", 2.0), "\u{FFFD}…");
    let units: Vec<u16> = "😀😀😀".encode_utf16().collect();
    assert_eq!(truncate_units(&units, 2.0), vec![0xD83D, 0x2026]);
    assert_eq!(truncate_units(&units, 6.0), units);
    assert_eq!(
        String::from_utf16_lossy(&truncate_units(&units, 4.0)),
        truncate("😀😀😀", 4.0)
    );
}

#[test]
fn a_string_input_is_summarised_per_utf16_unit_with_split_pairs_replaced() {
    let call = ToolCall {
        id: "t1".to_owned(),
        tool_use_id: "toolu_1".to_owned(),
        tool: "Read".to_owned(),
        input: serde_json::json!("a😀"),
        call_index: 1.0,
        result_index: 2.0,
        result_chars: 3.0,
        is_error: false,
        pinned: false,
    };
    // A lib manda as metades soltas (`1=\ud83d 2=\ude00`); uma `String` só guarda U+FFFD.
    assert_eq!(
        compact_call(&call).unwrap(),
        "t1 Read 0=a 1=\u{FFFD} 2=\u{FFFD} → ok 3ch"
    );
}
