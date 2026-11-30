//! O gatilho com o limiar de contexto longo da `compaction.avoid_long_context` (J42).

use super::*;

/// O compactador da Anthropic com o gatilho pela janela e o limiar de contexto longo.
const fn compactor(compact_at: Option<u64>, long_context: Option<u64>) -> Compactor {
    Compactor {
        native: Some(NativeApi::Anthropic),
        compact_at,
        usable: None,
        first: None,
        continues: false,
        long_context,
        previous: None,
    }
}

const fn size(tokens: u64, oversized: bool) -> Size {
    Size { tokens, oversized }
}

#[test]
fn the_long_context_triggers_the_compaction_only_past_the_threshold() {
    let limited = compactor(Some(750_000), Some(100_000));

    assert!(!limited.reached(size(100_000, false)));
    assert!(limited.reached(size(100_001, false)));
    assert!(!compactor(Some(750_000), None).reached(size(100_001, false)));
}

#[test]
fn the_native_trigger_goes_down_to_the_threshold_but_never_below_the_lowest_trigger() {
    assert_eq!(
        compactor(Some(750_000), Some(100_000)).native_trigger(size(1, false)),
        Some(100_000)
    );
    assert_eq!(
        compactor(Some(750_000), Some(20_000)).native_trigger(size(1, false)),
        Some(OVERSIZED_TRIGGER)
    );
    assert_eq!(
        compactor(None, Some(100_000)).native_trigger(size(1, false)),
        Some(100_000)
    );
    assert_eq!(
        compactor(Some(750_000), Some(100_000)).native_trigger(size(1, true)),
        Some(OVERSIZED_TRIGGER)
    );
    assert_eq!(
        compactor(Some(60_000), Some(100_000)).native_trigger(size(1, false)),
        Some(60_000)
    );
    assert_eq!(compactor(None, None).native_trigger(size(1, false)), None);
}
