// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::{Scope, Settings};

fn layer(scope: Scope, file: &str, values: &Value) -> (Scope, PathBuf, Map<String, Value>) {
    let Value::Object(values) = values.clone() else {
        unreachable!()
    };
    (scope, PathBuf::from(file), values)
}

const PATH: [&str; 3] = ["mcp", "servers", "x"];

#[test]
fn the_strongest_layer_gives_the_whole_value_without_the_fields_below() {
    let settings = Settings::from_files(vec![
        layer(
            Scope::Instance,
            "/i.json",
            &json!({"mcp": {"servers": {"x": {"command": "a", "env": {"A": "1"}}}}}),
        ),
        layer(
            Scope::Workspace,
            "/w.json",
            &json!({"mcp": {"servers": {"x": {"command": "b"}}}}),
        ),
    ]);

    assert_eq!(
        settings.strongest_at(&PATH),
        Some((
            &json!({"command": "b"}),
            Some(Scope::Workspace),
            Some(Path::new("/w.json"))
        ))
    );
}

#[test]
fn a_layer_without_the_value_leaves_the_one_below() {
    let settings = Settings::from_files(vec![
        layer(
            Scope::Instance,
            "/i.json",
            &json!({"mcp": {"servers": {"x": {"command": "a"}}}}),
        ),
        layer(
            Scope::Workspace,
            "/w.json",
            &json!({"mcp": {"enabled": true}}),
        ),
    ]);

    assert_eq!(
        settings.strongest_at(&PATH),
        Some((
            &json!({"command": "a"}),
            Some(Scope::Instance),
            Some(Path::new("/i.json"))
        ))
    );
}

#[test]
fn a_null_in_the_strongest_layer_or_above_the_value_erases_it() {
    let below = layer(
        Scope::Instance,
        "/i.json",
        &json!({"mcp": {"servers": {"x": {"command": "a"}}}}),
    );
    for erased in [
        json!({"mcp": {"servers": {"x": null}}}),
        json!({"mcp": {"servers": null}}),
    ] {
        let settings = Settings::from_files(vec![
            below.clone(),
            layer(Scope::Workspace, "/w.json", &erased),
        ]);

        assert_eq!(settings.strongest_at(&PATH), None, "{erased}");
    }
    assert_eq!(Settings::default().strongest_at(&PATH), None);
}
