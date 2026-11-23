//! O texto de um evento do cache do prompt (J15, J36): a quebra com os motivos, ou a falta
//! esperada, no aviso do `trama run` e no `trama thread show`.

use trama_core::{CacheEvent, CacheEventKind, CacheParameter, CacheReason, MessageChange};

/// O evento numa linha: o tipo e os motivos.
pub fn describe(event: &CacheEvent) -> String {
    let kind = match event.kind {
        CacheEventKind::Break => "quebra de cache",
        CacheEventKind::ExpectedMiss => "falta esperada de cache",
    };
    let reasons: Vec<_> = event.reasons.iter().map(reason).collect();
    let reasons = if reasons.is_empty() {
        "sem motivo identificado".to_owned()
    } else {
        reasons.join("; ")
    };
    format!(
        "{kind}: {reasons} (lidos {}, gravados {})",
        event.cache_read, event.cache_write
    )
}

fn reason(reason: &CacheReason) -> String {
    match reason {
        CacheReason::ModelSwitch { from } => format!("troca de modelo, depois de {from}"),
        CacheReason::Compaction => "compactação da thread".to_owned(),
        CacheReason::TtlExpired { ttl, elapsed_ms } => format!(
            "TTL de {} vencido: o request anterior começou há {} s",
            ttl.as_str(),
            elapsed_ms / 1_000
        ),
        CacheReason::ParameterChanged { parameter } => {
            format!("{} mudou", parameter_name(*parameter))
        }
        CacheReason::Messages { change, start } => format!(
            "mensagens {} a partir da {}ª",
            change_name(*change),
            start + 1
        ),
        part => changed_part(part),
    }
}

/// Uma tool ou uma seção do system prompt que mudou.
fn changed_part(reason: &CacheReason) -> String {
    match reason {
        CacheReason::ToolAdded { name } => format!("tool `{name}` adicionada"),
        CacheReason::ToolRemoved { name } => format!("tool `{name}` removida"),
        CacheReason::ToolChanged { name } => format!("tool `{name}` mudou"),
        CacheReason::ToolsReordered => "tools fora de ordem".to_owned(),
        CacheReason::SystemSectionAdded { name } => {
            format!("seção `{name}` do system prompt adicionada")
        }
        CacheReason::SystemSectionRemoved { name } => {
            format!("seção `{name}` do system prompt removida")
        }
        CacheReason::SystemSectionChanged { name } => {
            format!("seção `{name}` do system prompt mudou")
        }
        other => format!("{other:?}"),
    }
}

const fn parameter_name(parameter: CacheParameter) -> &'static str {
    match parameter {
        CacheParameter::Effort => "effort",
        CacheParameter::Thinking => "thinking",
        CacheParameter::Ttl => "TTL",
    }
}

const fn change_name(change: MessageChange) -> &'static str {
    match change {
        MessageChange::Appended => "acrescentadas",
        MessageChange::Edited => "editadas",
        MessageChange::Truncated => "cortadas no fim",
        MessageChange::Inserted => "inseridas",
        MessageChange::Replaced => "trocadas",
    }
}

#[cfg(test)]
#[path = "cache_event_tests.rs"]
mod tests;
