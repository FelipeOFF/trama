//! O id com que o modelo cita uma tool MCP: o nome do servidor e o da tool, saneados e juntos por
//! `__`, como na referência.

/// O separador entre o servidor e a tool no id.
const SEPARATOR: &str = "__";

/// O id mais longo de uma tool que o modelo vê: uma mais longa fica de fora, como no Claude Code.
pub const MAX_LEN: usize = 128;

/// O id da tool `tool` do servidor `server`, ou `None` quando uma das partes não tem letra nem
/// número ASCII.
pub fn tool_id(server: &str, tool: &str) -> Option<String> {
    Some(format!("{}{SEPARATOR}{}", part(server)?, part(tool)?))
}

/// Uma parte do id: cada caractere fora de `A-Za-z0-9_-` vira `_`, e cada sequência de `_` vira
/// um só, para o separador não aparecer dentro da parte.
pub fn part(name: &str) -> Option<String> {
    let mut sanitized = String::with_capacity(name.len());
    for character in name.chars() {
        let character = if character.is_ascii_alphanumeric() || character == '-' {
            character
        } else {
            '_'
        };
        if !(character == '_' && sanitized.ends_with('_')) {
            sanitized.push(character);
        }
    }
    sanitized
        .chars()
        .any(|character| character.is_ascii_alphanumeric())
        .then_some(sanitized)
}

#[cfg(test)]
#[path = "tool_id_tests.rs"]
mod tests;
