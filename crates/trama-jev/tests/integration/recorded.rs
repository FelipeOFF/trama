//! O porte contra os casos gravados da lib TypeScript (fast-jev-compaction, commit
//! `e3f262a7f4d42bd8dd32ced30d26176f7cb545b0`).
//!
//! O rust-anything 1.5.1 rodou cada função da lib nos casos que ele mesmo gera e nos de
//! `tests/recording/gen-inputs.mjs`, e guardou em `tests/fixtures/` o que ela devolveu ou se
//! falhou. As funções que pedem um Jev ou um `fetch` foram gravadas pelo
//! `tests/recording/harness.ts`, com os dois falsos. Cada caso volta aqui pelo [`replay`] e
//! precisa dar o mesmo resultado, comparado como o `diff` do rust-anything compara: os valores
//! codificados com os marcadores dele, em que uma chave `undefined` não é uma chave ausente. Um
//! caso que falhou na lib precisa falhar no porte, com qualquer mensagem.
//!
//! Para regravar, num clone da lib nesse commit, fora do repositório e com `npm ci`:
//!
//! 1. copie `harness.ts` para `harness/index.ts` do clone;
//! 2. `rust-anything bridge <clone> <unidade>` para `src/state.ts`, `src/request.ts`,
//!    `src/compact.ts` e `harness/`;
//! 3. `node --import=<clone>/node_modules/tsx/dist/loader.mjs --import=./no-network.mjs
//!    gen-inputs.mjs <clone> <saída>`;
//! 4. `rust-anything record <crate> --inputs <saída>/inputs-<unidade>.jsonl` com os mesmos dois
//!    `--node-arg=--import=…`, sem `TYPESAFE_API_KEY` no ambiente;
//! 5. `python3 write-ports.py <clone>/rust <este crate>` e `rust-anything refresh`, `diff` e
//!    `gate` em cada crate de ponte;
//! 6. `gzip -9 -n` de cada `cases.jsonl` para `tests/fixtures/<unidade>.jsonl.gz`.

// Testes ficam fora da cobertura; falhas de asserção encerram o teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::replay;

use std::io::Read as _;
use std::path::Path;

use serde_json::{Map, Value};

/// O valor como o `diff` do rust-anything o compara: os dois lados codificados com os
/// marcadores e as chaves de índice primeiro, como num objeto do JS. O porte chega ao JS por
/// JSON, então o `-0` dele vira marcador.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, Value)> = map
                .iter()
                .map(|(key, item)| (key, canonical(item)))
                .collect();
            entries.sort_by_key(|(key, _)| array_key(key).map_or((1, 0), |index| (0, index)));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| (key.clone(), item))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Number(n) => {
            let n = n.as_f64().unwrap();
            if n == 0.0 && n.is_sign_negative() {
                serde_json::json!({ "$num": "-0" })
            } else {
                Value::from(n)
            }
        }
        other => other.clone(),
    }
}

/// O índice que uma chave de objeto nomeia no JS: um inteiro canônico abaixo de 2^32 - 1.
fn array_key(key: &str) -> Option<u32> {
    key.parse::<u32>()
        .ok()
        .filter(|index| *index != u32::MAX && index.to_string() == key)
}

fn same(expected: &Value, actual: &Value) -> bool {
    let text = |value: &Value| serde_json::to_string(&canonical(value)).unwrap();
    text(expected) == text(actual)
}

fn cases(unit: &str) -> Vec<Value> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{unit}.jsonl.gz"));
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn replay_unit(unit: &str) {
    let cases = cases(unit);
    let mut failures = Vec::new();
    for (line, case) in cases.iter().enumerate() {
        let name = case["fn"].as_str().unwrap();
        let args = case["args"].as_array().unwrap();
        let outcome = match replay::call(name, args) {
            Some(outcome) => outcome,
            None => replay::call_async(name, args)
                .await
                .expect("função gravada desconhecida"),
        };
        let matches = match (case.get("ok"), &outcome) {
            (Some(expected), Ok(actual)) => same(expected, actual),
            (None, Err(_)) => true,
            _ => false,
        };
        if !matches {
            failures.push(format!(
                "{unit}:{}: {name}: esperado {:?}, veio {outcome:?}",
                line + 1,
                case.get("ok").or_else(|| case.get("error"))
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} de {} casos divergem; os primeiros:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(5)
            .map(|f| f.chars().take(1500).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn state_matches_the_recorded_cases() {
    replay_unit("state").await;
}

#[tokio::test(flavor = "current_thread")]
async fn compact_matches_the_recorded_cases() {
    replay_unit("compact").await;
}

#[tokio::test(flavor = "current_thread")]
async fn request_matches_the_recorded_cases() {
    replay_unit("request").await;
}

#[tokio::test(flavor = "current_thread")]
async fn compaction_and_client_match_the_recorded_cases() {
    replay_unit("harness").await;
}
