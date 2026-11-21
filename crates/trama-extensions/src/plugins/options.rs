//! As opções do plugin (I53 do grill do M4b): o `userConfig` do manifesto, com os valores que a
//! pessoa deu ao Claude Code.
//!
//! O Claude Code guarda os valores não sensíveis em `pluginConfigs.<id>.options` do
//! `~/.claude/settings.json`, e os sensíveis no cofre do sistema, que o Trama não lê. Uma opção não
//! sensível vale o que a pessoa deu, senão o `default` do manifesto, senão vazio; uma sensível fica
//! vazia.

use serde_json::{Map, Value};

/// Uma opção do `userConfig` de um plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginOption {
    /// A chave da opção no `userConfig`.
    pub key: String,
    /// O valor como texto, com uma lista juntada por vírgulas; vazio numa opção sensível.
    pub value: String,
    /// Se o Claude Code guarda o valor no cofre do sistema.
    pub sensitive: bool,
}

impl PluginOption {
    /// A variável com que os hooks do plugin leem a opção: `CLAUDE_PLUGIN_OPTION_` e a chave em
    /// maiúsculas.
    pub fn variable(&self) -> String {
        format!("CLAUDE_PLUGIN_OPTION_{}", self.key.to_uppercase())
    }

    /// O marcador com que o manifesto, os `args` dos hooks e o corpo das skills citam a opção.
    pub fn placeholder(&self) -> String {
        format!("${{user_config.{}}}", self.key)
    }
}

/// As opções que o manifesto declara, na ordem dele, com os valores que a pessoa deu em `saved`.
pub fn read(
    manifest: &Map<String, Value>,
    saved: Option<&Map<String, Value>>,
) -> Vec<PluginOption> {
    let Some(declared) = manifest.get("userConfig").and_then(Value::as_object) else {
        return Vec::new();
    };
    declared
        .iter()
        .map(|(key, spec)| {
            let sensitive = spec
                .get("sensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let value = if sensitive {
                String::new()
            } else {
                saved
                    .and_then(|saved| saved.get(key))
                    .or_else(|| spec.get("default"))
                    .map(text)
                    .unwrap_or_default()
            };
            PluginOption {
                key: key.clone(),
                value,
                sensitive,
            }
        })
        .collect()
}

/// O valor como texto: um texto como está, uma lista com os itens juntados por vírgulas e o resto
/// como JSON.
fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(text).collect::<Vec<_>>().join(","),
        other => other.to_string(),
    }
}
