// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde::Deserialize;
use serde_json::json;

use super::*;

/// Uma nota que mudou de formato duas vezes: v1 `{"texto"}`, v2 `{"text"}`, v3 `{"text",
/// "pinned"}`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Note {
    text: String,
    pinned: bool,
}

fn rename_texto(value: Value) -> Result<Value, String> {
    let text = value.get("texto").cloned().ok_or("falta texto")?;
    Ok(json!({ "text": text }))
}

fn add_pinned(mut value: Value) -> Result<Value, String> {
    let object = value.as_object_mut().ok_or("não é objeto")?;
    object.insert("pinned".to_owned(), Value::Bool(false));
    Ok(value)
}

impl Evolving for Note {
    const KIND: &'static str = "note";
    const CURRENT: u32 = 3;
    const STEPS: &'static [Step] = &[
        Step {
            from: 1,
            evolve: rename_texto,
        },
        Step {
            from: 2,
            evolve: add_pinned,
        },
    ];
}

#[test]
fn a_v1_payload_goes_through_every_step_up_to_v3() {
    let decoded = decode::<Note>(1, r#"{"texto":"olá"}"#).unwrap();

    assert_eq!(
        decoded,
        Decoded {
            value: Note {
                text: "olá".to_owned(),
                pinned: false,
            },
            evolved_from: Some(1),
        }
    );
}

#[test]
fn an_encoded_payload_is_at_the_current_version_and_reads_back_without_evolving() {
    let note = Note {
        text: "fixada".to_owned(),
        pinned: true,
    };

    let (version, json) = encode(&note).unwrap();

    assert_eq!(version, 3);
    assert_eq!(json, r#"{"text":"fixada","pinned":true}"#);
    assert_eq!(
        decode::<Note>(version, &json).unwrap(),
        Decoded {
            value: note,
            evolved_from: None,
        }
    );
}

/// A mesma nota, mas sem o passo da v1 para a v2.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct Gapped(Note);

impl Evolving for Gapped {
    const KIND: &'static str = "gapped";
    const CURRENT: u32 = 3;
    const STEPS: &'static [Step] = &[Step {
        from: 2,
        evolve: add_pinned,
    }];
}

#[test]
fn a_missing_step_stops_the_evolution() {
    let error = decode::<Gapped>(1, r#"{"texto":"sem passo"}"#).unwrap_err();

    assert_eq!(
        error,
        EvolutionError::MissingStep {
            kind: "gapped",
            from: 1,
        }
    );
}

#[test]
fn a_payload_without_the_shape_of_its_version_is_malformed() {
    let error = decode::<Note>(1, r#"{"text":"já no formato da v2"}"#).unwrap_err();

    assert_eq!(
        error,
        EvolutionError::Malformed {
            kind: "note",
            version: 1,
            reason: "falta texto".to_owned(),
        }
    );
    assert!(matches!(
        decode::<Note>(3, "não é json").unwrap_err(),
        EvolutionError::Malformed { version: 3, .. }
    ));
}

#[test]
fn a_payload_newer_than_the_binary_is_refused() {
    let error = decode::<Note>(4, r#"{"text":"do futuro","pinned":false}"#).unwrap_err();

    assert_eq!(
        error,
        EvolutionError::TooNew {
            kind: "note",
            stored: 4,
            current: 3,
        }
    );
}
