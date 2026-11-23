//! As settings do preço e da retenção do uso (J21, J41, J42, J45): `models.<id>.pricing` e
//! `usage.retention_days` valem só na instância, e o schema confere a forma do preço.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use serde_json::{Map, Value, json};
use trama_runtime::{SettingsError, SettingsSchema, SettingsScope};

fn object(value: Value) -> Map<String, Value> {
    let Value::Object(map) = value else {
        panic!("{value} não é um objeto")
    };
    map
}

/// Os problemas do arquivo, como `(chave, mensagem)`.
fn problems(values: Value, scope: SettingsScope) -> Vec<(String, String)> {
    SettingsSchema::trama()
        .unwrap()
        .check(&object(values), scope, Path::new("settings.json"))
        .into_iter()
        .map(|problem| match problem {
            SettingsError::Invalid { key, message, .. } => (key, message),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn a_full_price() -> Value {
    json!({
        "input": 3,
        "output": 15,
        "cache_read": 0.3,
        "cache_write_5m": 3.75,
        "cache_write_1h": 6,
        "long_context_threshold": 200_000,
        "long_context": { "input": 6, "output": 22.5 },
        "fast": { "input": 6, "output": 30, "cache_read": 0.6 },
        "currency": "EUR",
        "since": "2026-12-01",
    })
}

#[test]
fn the_instance_file_takes_a_full_price_and_the_retention() {
    let values = json!({
        "models": {
            "anthropic/claude-opus-5-5": { "pricing": a_full_price() },
            "openrouter/anthropic/claude-opus-5.5": {
                "pricing": { "input": 4, "output": 20 },
                "prompt_cache": { "ttl": "5m" },
            },
        },
        "usage": { "retention_days": 0 },
    });

    assert_eq!(problems(values, SettingsScope::Instance), []);
}

#[test]
fn the_workspace_file_refuses_the_price_and_the_usage_but_takes_the_cache_of_the_model() {
    let values = json!({
        "models": {
            "anthropic/claude-opus-5-5": {
                "pricing": { "input": 4, "output": 20 },
                "prompt_cache": { "ttl": "5m" },
            },
        },
        "usage": { "retention_days": 30 },
    });

    let refused = problems(values, SettingsScope::Workspace);

    let keys: Vec<&str> = refused.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(keys, ["models.anthropic/claude-opus-5-5.pricing", "usage"]);
    for (key, message) in &refused {
        assert!(
            message.contains("só vale nas settings da instância"),
            "{key}: {message}"
        );
    }
    let cache_only =
        json!({ "models": { "anthropic/claude-opus-5-5": { "prompt_cache": { "ttl": "5m" } } } });
    assert_eq!(problems(cache_only, SettingsScope::Workspace), []);
}

#[test]
fn a_price_without_input_or_output_is_refused() {
    for (price, missing) in [
        (json!({ "output": 15 }), "input"),
        (json!({ "input": 3 }), "output"),
    ] {
        let values = json!({ "models": { "a/b": { "pricing": price } } });

        let refused = problems(values, SettingsScope::Instance);

        assert_eq!(
            refused,
            [(
                "models.a/b.pricing".to_owned(),
                format!("falta a chave `{missing}`")
            )]
        );
    }
    let tier = json!({ "models": { "a/b": { "pricing": { "input": 1, "output": 2, "fast": { "input": 2 } } } } });
    assert_eq!(
        problems(tier, SettingsScope::Instance),
        [(
            "models.a/b.pricing.fast".to_owned(),
            "falta a chave `output`".to_owned()
        )]
    );
}

#[test]
fn a_price_or_a_retention_out_of_the_form_is_refused_with_the_key() {
    let values = json!({
        "models": { "a/b": { "pricing": {
            "input": -1,
            "output": "15",
            "long_context_threshold": 1.5,
            "currency": 1,
            "since": "01/12/2026",
            "extra": 1,
        } } },
        "usage": { "retention_days": -1 },
    });

    let mut keys: Vec<String> = problems(values, SettingsScope::Instance)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    keys.sort_unstable();

    assert_eq!(
        keys,
        [
            "models.a/b.pricing",
            "models.a/b.pricing.currency",
            "models.a/b.pricing.input",
            "models.a/b.pricing.long_context_threshold",
            "models.a/b.pricing.output",
            "models.a/b.pricing.since",
            "usage.retention_days",
        ]
    );
}

#[test]
fn a_since_that_does_not_exist_in_the_calendar_is_refused() {
    let price = |since: &str| {
        json!({ "models": { "a/b": { "pricing": {
            "input": 1, "output": 1, "since": since,
        } } } })
    };

    assert_eq!(
        problems(price("2026-02-31"), SettingsScope::Instance),
        [(
            "models.a/b.pricing.since".to_owned(),
            "precisa ser uma data que existe no calendário".to_owned()
        )]
    );
    assert_eq!(problems(price("2028-02-29"), SettingsScope::Instance), []);
}
