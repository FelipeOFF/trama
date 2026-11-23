// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use jiff::tz::{TimeZone, offset};
use trama_core::Timestamp;

use super::*;

#[test]
fn the_model_loses_only_a_closing_bracket_suffix() {
    assert_eq!(bare_model("claude-opus-5-5[1m]"), "claude-opus-5-5");
    assert_eq!(bare_model("gpt-5.5[effort=high]"), "gpt-5.5");
    assert_eq!(bare_model("gpt-5.5"), "gpt-5.5");
    assert_eq!(bare_model("[1m]"), "[1m]");
    assert_eq!(bare_model("modelo[aberto"), "modelo[aberto");
}

#[test]
fn the_vendor_is_the_owner_of_the_model() {
    let cases = [
        ("anthropic", "claude-opus-5-5", "anthropic"),
        ("openai", "gpt-5.5", "openai"),
        ("chatgpt", "gpt-5.6-sol", "openai"),
        ("google", "gemini-3-pro", "google"),
        ("grok", "grok-5", "xai"),
        ("opencode", "claude-sonnet-5", "anthropic"),
        ("opencode-go", "gpt-5.5", "openai"),
        ("copilot", "gemini-3-pro", "google"),
        ("opencode", "grok-code", "xai"),
        ("openrouter", "anthropic/claude-opus-5.5", "anthropic"),
        ("openrouter", "meta-llama/llama-5", "meta-llama"),
        ("opencode-go", "kimi-k3", "moonshot"),
        ("opencode-go", "glm-5", "opencode-go"),
        ("meu", "modelo-local", "meu"),
    ];
    for (access, model, vendor) in cases {
        assert_eq!(model_vendor(access, model), vendor, "{access}/{model}");
    }
}

#[test]
fn the_local_day_is_the_date_in_the_zone() {
    // 2025-11-17T02:59Z.
    let at = Timestamp::from_millis(1_763_348_340_000);
    assert_eq!(local_day(at, &TimeZone::UTC), "2025-11-17");
    assert_eq!(local_day(at, &TimeZone::fixed(offset(-3))), "2025-11-16");
    assert_eq!(
        local_day(Timestamp::from_millis(i64::MAX), &TimeZone::UTC),
        "1970-01-01"
    );
}
