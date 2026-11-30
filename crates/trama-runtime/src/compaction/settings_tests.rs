// Assertions fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;
use trama_db::CompactionModes;

use super::CompactionSettings;
use crate::Settings;

fn read(values: &[(&str, serde_json::Value)]) -> CompactionSettings {
    let settings = values
        .iter()
        .fold(Settings::default(), |settings, (key, value)| {
            settings.with(key, value.clone())
        });
    CompactionSettings::read(&settings).unwrap()
}

#[test]
fn a_thread_budgets_64_kib_and_a_subagent_s_thread_128_000_bytes_as_the_reference() {
    let settings = read(&[]);
    let thread = settings
        .clone()
        .for_thread(CompactionModes::default(), false);
    let subagent = settings.for_thread(CompactionModes::default(), true);
    assert_eq!(thread.soft_max_bytes, 65_536);
    assert_eq!(subagent.soft_max_bytes, 128_000);
}

#[test]
fn a_budget_above_the_ceiling_keeps_the_ceiling() {
    let settings = read(&[
        ("compaction.soft_max_bytes", json!(1_000_000)),
        ("compaction.subagent_soft_max_bytes", json!(1_000_000)),
    ]);
    let modes = CompactionModes::default();
    assert_eq!(
        settings.clone().for_thread(modes, false).soft_max_bytes,
        65_536
    );
    assert_eq!(settings.for_thread(modes, true).soft_max_bytes, 128_000);
}

#[test]
fn a_lower_budget_holds_for_each_kind_of_thread() {
    let settings = read(&[
        ("compaction.soft_max_bytes", json!(8_000)),
        ("compaction.subagent_soft_max_bytes", json!(16_000)),
    ]);
    let modes = CompactionModes::default();
    assert_eq!(
        settings.clone().for_thread(modes, false).soft_max_bytes,
        8_000
    );
    assert_eq!(settings.for_thread(modes, true).soft_max_bytes, 16_000);
}
