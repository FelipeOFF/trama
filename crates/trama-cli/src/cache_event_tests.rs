// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::{CacheTtl, MessageChange};

use super::*;

fn event(kind: CacheEventKind, reasons: Vec<CacheReason>) -> CacheEvent {
    CacheEvent {
        kind,
        reasons,
        predecessor: None,
        baseline: None,
        cache_read: 0,
        cache_write: 12,
    }
}

#[test]
fn each_reason_reads_in_one_line() {
    let name = || "x".to_owned();
    let reasons = vec![
        CacheReason::ToolAdded { name: name() },
        CacheReason::ToolRemoved { name: name() },
        CacheReason::ToolChanged { name: name() },
        CacheReason::ToolsReordered,
        CacheReason::SystemSectionAdded { name: name() },
        CacheReason::SystemSectionRemoved { name: name() },
        CacheReason::SystemSectionChanged { name: name() },
        CacheReason::TtlExpired {
            ttl: CacheTtl::FiveMinutes,
            elapsed_ms: 301_000,
        },
        CacheReason::ParameterChanged {
            parameter: CacheParameter::Effort,
        },
        CacheReason::ParameterChanged {
            parameter: CacheParameter::Thinking,
        },
    ]
    .into_iter()
    .chain(
        [
            MessageChange::Appended,
            MessageChange::Edited,
            MessageChange::Truncated,
            MessageChange::Inserted,
            MessageChange::Replaced,
        ]
        .map(|change| CacheReason::Messages { change, start: 0 }),
    )
    .collect();

    assert_eq!(
        describe(&event(CacheEventKind::Break, reasons)),
        "quebra de cache: tool `x` adicionada; tool `x` removida; tool `x` mudou; tools fora de \
         ordem; seção `x` do system prompt adicionada; seção `x` do system prompt removida; seção \
         `x` do system prompt mudou; TTL de 5m vencido: o request anterior começou há 301 s; \
         effort mudou; thinking mudou; mensagens acrescentadas a partir da 1ª; mensagens \
         editadas a partir da 1ª; mensagens cortadas no fim a partir da 1ª; mensagens inseridas \
         a partir da 1ª; mensagens trocadas a partir da 1ª (lidos 0, gravados 12)"
    );
}

#[test]
fn an_expected_miss_says_the_model_switch_or_the_compaction() {
    let switch = CacheReason::ModelSwitch {
        from: "anthropic/claude-opus-5-5".to_owned(),
    };
    assert_eq!(
        describe(&event(CacheEventKind::ExpectedMiss, vec![switch])),
        "falta esperada de cache: troca de modelo, depois de anthropic/claude-opus-5-5 (lidos 0, \
         gravados 12)"
    );
    assert_eq!(
        describe(&event(
            CacheEventKind::ExpectedMiss,
            vec![CacheReason::Compaction]
        )),
        "falta esperada de cache: compactação da thread (lidos 0, gravados 12)"
    );
    assert_eq!(
        describe(&event(CacheEventKind::Break, Vec::new())),
        "quebra de cache: sem motivo identificado (lidos 0, gravados 12)"
    );
}
