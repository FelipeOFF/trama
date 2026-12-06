//! As âncoras do Delta que o CLI não resolve (#193).
//!
//! O `thread data` resolve em `$resolved_offset` as âncoras de buffer, mas não o alvo de um
//! comentário, que é um `DiffAnchor`: um `Fragment {buffer_id, fragment_id, bias}`, sem o
//! deslocamento, ou um `Diff` sobre um arquivo. Um fragmento é o trecho de uma inserção do CRDT,
//! e o `offset` dele conta a partir do começo da inserção. Uma âncora resolvida da mesma inserção
//! no mesmo buffer dá onde a inserção está no texto, e a âncora sem resolução fica à mesma
//! distância dela. Numa thread real do Claude Agent, nenhuma âncora resolvida alcança a inserção
//! do alvo, e o trecho sai da citação entregue com o comentário ([`super::comments`]).

use std::collections::HashMap;

use serde_json::Value;

/// As âncoras resolvidas de um `thread data`, por buffer e inserção.
#[derive(Debug, Clone, Default)]
pub struct Anchors {
    /// O deslocamento na inserção e o resolvido no texto de cada âncora.
    by_insertion: HashMap<String, Vec<(u64, u64)>>,
}

/// O buffer e a inserção de um fragmento, e o deslocamento dele na inserção.
fn fragment(anchor: &Value) -> Option<(String, u64)> {
    let place = anchor.get("$value")?;
    let fragment = place.get("fragment_id")?;
    let insertion = fragment.get("insertion_id")?;
    let offset = fragment.get("offset")?.as_u64()?;
    let buffer = place.get("buffer_id").unwrap_or(&Value::Null);
    Some((format!("{buffer}|{insertion}"), offset))
}

impl Anchors {
    /// Junta as âncoras resolvidas de `value`, em qualquer profundidade.
    pub fn collect(value: &Value) -> Self {
        let mut anchors = Self::default();
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            match value {
                Value::Object(object) => {
                    if let Some(resolved) = object.get("$resolved_offset").and_then(Value::as_u64)
                        && let Some((key, offset)) = fragment(value)
                    {
                        anchors
                            .by_insertion
                            .entry(key)
                            .or_default()
                            .push((offset, resolved));
                    }
                    pending.extend(object.values());
                }
                Value::Array(items) => pending.extend(items),
                _ => {}
            }
        }
        anchors
    }

    /// O deslocamento da âncora num texto de `len` bytes: o resolvido pelo CLI, o começo ou o fim
    /// do buffer, ou o da âncora resolvida mais perto na mesma inserção. `None` num alvo de
    /// arquivo (`Diff`) ou sem âncora resolvida na inserção.
    pub fn resolve(&self, anchor: &Value, len: usize) -> Option<usize> {
        let len = u64::try_from(len).ok()?;
        let offset = match anchor.get("$variant").and_then(Value::as_str) {
            Some("Diff") => return None,
            _ if anchor.get("$resolved_offset").is_some() => {
                anchor.get("$resolved_offset")?.as_u64()?
            }
            Some("Start") => 0,
            Some("End") => len,
            _ => self.nearest(anchor)?,
        };
        (offset <= len)
            .then(|| usize::try_from(offset).ok())
            .flatten()
    }

    /// O deslocamento de uma âncora sem `$resolved_offset`, pela âncora resolvida mais perto na
    /// mesma inserção.
    fn nearest(&self, anchor: &Value) -> Option<u64> {
        let (key, offset) = fragment(anchor)?;
        let &(known, resolved) = self
            .by_insertion
            .get(&key)?
            .iter()
            .min_by_key(|(known, _)| known.abs_diff(offset))?;
        if offset >= known {
            resolved.checked_add(offset - known)
        } else {
            resolved.checked_sub(known - offset)
        }
    }
}
