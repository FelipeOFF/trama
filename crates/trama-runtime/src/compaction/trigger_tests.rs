// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_llm::Model;

use super::*;

fn model(window: Option<u64>, output: Option<u32>, output_in_window: bool) -> Model {
    Model {
        context_window: window,
        max_output_tokens: output,
        output_in_window,
        ..Model::new("modelo")
    }
}

#[test]
fn the_trigger_is_three_quarters_of_the_usable_window_rounded_to_ten_thousand() {
    assert_eq!(
        compact_at(&model(Some(200_000), None, false)),
        Some(150_000)
    );
    assert_eq!(
        compact_at(&model(Some(1_000_000), None, false)),
        Some(750_000)
    );
    assert_eq!(
        compact_at(&model(Some(272_000), None, false)),
        Some(200_000)
    );
    assert_eq!(
        compact_at(&model(Some(128_000), None, false)),
        Some(100_000)
    );
}

#[test]
fn the_output_comes_out_of_the_window_only_when_the_model_counts_it() {
    assert_eq!(
        compact_at(&model(Some(200_000), Some(64_000), true)),
        Some(100_000)
    );
    assert_eq!(
        compact_at(&model(Some(200_000), Some(64_000), false)),
        Some(150_000)
    );
    // Uma saída que não cabe na janela não conta.
    assert_eq!(
        compact_at(&model(Some(60_000), Some(64_000), true)),
        Some(50_000)
    );
}

#[test]
fn the_trigger_does_not_go_below_fifty_thousand_or_the_whole_window() {
    assert_eq!(compact_at(&model(Some(60_000), None, false)), Some(50_000));
    assert_eq!(compact_at(&model(Some(30_000), None, false)), Some(30_000));
    assert_eq!(compact_at(&model(Some(8_000), None, false)), Some(8_000));
}

#[test]
fn the_trigger_leaves_ten_thousand_tokens_of_the_window_when_the_floor_allows() {
    // 75% de 64k arredonda para 50k, que fica abaixo do teto de 54k.
    assert_eq!(compact_at(&model(Some(64_000), None, false)), Some(50_000));
    // Num modelo de 52k, 75% fica abaixo do piso de 50k, que é maior que o teto.
    assert_eq!(compact_at(&model(Some(52_000), None, false)), Some(50_000));
}

#[test]
fn without_the_window_there_is_no_trigger() {
    assert_eq!(compact_at(&model(None, Some(8_000), true)), None);
}

#[test]
fn the_usable_window_takes_out_the_output_that_the_model_counts() {
    assert_eq!(
        usable_window(&model(Some(200_000), Some(64_000), true)),
        Some(136_000)
    );
    assert_eq!(
        usable_window(&model(Some(200_000), Some(64_000), false)),
        Some(200_000)
    );
    assert_eq!(usable_window(&model(None, None, false)), None);
}
