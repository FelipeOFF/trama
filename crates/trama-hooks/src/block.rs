//! O bloco `hooks` cru, como está num arquivo.
//!
//! No schema do Claude Code, ele tem os eventos, a lista de grupos de cada evento e os handlers de
//! cada grupo, na chave `hooks` dele. Quem só lê ou troca campos dos handlers percorre o bloco por
//! aqui, sem passar pelo [`crate::parse`].

use serde_json::{Map, Value};

/// Os handlers do bloco, cada um com o nome do evento, na ordem do arquivo. Uma parte fora do
/// schema fica de fora.
pub fn handlers(block: &Value) -> impl Iterator<Item = (&String, &Map<String, Value>)> {
    block
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(event, groups)| {
            groups
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|group| group.get("hooks")?.as_array())
                .flatten()
                .filter_map(Value::as_object)
                .map(move |handler| (event, handler))
        })
}

/// Os handlers do bloco, para trocar campos deles, na ordem do arquivo. Uma parte fora do schema
/// fica de fora.
pub fn handlers_mut(block: &mut Value) -> impl Iterator<Item = &mut Map<String, Value>> {
    block
        .as_object_mut()
        .into_iter()
        .flat_map(|events| events.values_mut())
        .filter_map(Value::as_array_mut)
        .flatten()
        .filter_map(|group| group.get_mut("hooks"))
        .filter_map(Value::as_array_mut)
        .flatten()
        .filter_map(Value::as_object_mut)
}

#[cfg(test)]
#[path = "block_tests.rs"]
mod tests;
