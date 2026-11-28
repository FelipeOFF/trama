//! O frontmatter YAML do `SKILL.md` (I12 do grill do M4b): os campos que o Trama usa e o corpo
//! depois dele.
//!
//! O frontmatter fica entre duas linhas `---`, a primeira no começo do arquivo. Um campo
//! desconhecido é ignorado sem aviso, como no Claude Code. Um campo conhecido com o tipo errado é
//! ignorado com um problema, e um YAML que não vale deixa a skill sem nenhum campo, também com um
//! problema.

use serde_json::{Map, Value};

use super::SkillAction;

/// The key under `metadata` that gives a skill a role in the app (#153, L23).
const ACTION_KEY: &str = "trama-action";

/// A linha que abre e fecha o frontmatter.
const DELIMITER: &str = "---";

/// Os campos do frontmatter que o Trama usa; os outros são aceitos e ignorados.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    pub name: Option<String>,
    pub description: Option<String>,
    pub when_to_use: Option<String>,
    pub user_invocable: Option<bool>,
    pub disable_model_invocation: Option<bool>,
    pub arguments: Vec<String>,
    pub argument_hint: Option<String>,
    /// O mapa de eventos de hook, como veio, para o motor de hooks ler na invocação.
    pub hooks: Option<Value>,
    /// The role `metadata.trama-action` gives the skill, such as the Merge button's.
    pub action: Option<SkillAction>,
}

/// Um `SKILL.md` lido: os campos, o corpo sem as linhas em branco das pontas e o que estava
/// errado no frontmatter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub fields: Fields,
    pub body: String,
    pub problems: Vec<String>,
}

/// Os campos e o corpo do texto de um `SKILL.md`.
pub fn parse(text: &str) -> Parsed {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut problems = Vec::new();
    let (fields, body) = match split(text) {
        Split::Plain(body) => (Fields::default(), body),
        Split::Unclosed(body) => {
            problems.push(
                "falta a linha `---` que fecha o frontmatter, e a skill carregou sem campos"
                    .to_owned(),
            );
            (Fields::default(), body)
        }
        Split::Closed { yaml, body } => (read(yaml, &mut problems), body),
    };
    Parsed {
        fields,
        body: trimmed(body).to_owned(),
        problems,
    }
}

/// Onde o frontmatter termina.
enum Split<'a> {
    /// O arquivo não começa por `---`: é todo corpo.
    Plain(&'a str),
    /// Começa por `---`, mas nenhuma linha o fecha: o corpo é o que vem depois da primeira.
    Unclosed(&'a str),
    Closed {
        yaml: &'a str,
        body: &'a str,
    },
}

fn split(text: &str) -> Split<'_> {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim_end() == DELIMITER) else {
        return Split::Plain(text);
    };
    let start = first.len();
    let mut end = start;
    for line in lines {
        if line.trim_end() == DELIMITER {
            return Split::Closed {
                yaml: &text[start..end],
                body: &text[end + line.len()..],
            };
        }
        end += line.len();
    }
    Split::Unclosed(&text[start..])
}

/// O texto sem as linhas em branco do começo nem o espaço do fim.
fn trimmed(body: &str) -> &str {
    let mut start = 0;
    for line in body.split_inclusive('\n') {
        if !line.trim().is_empty() {
            break;
        }
        start += line.len();
    }
    body[start..].trim_end()
}

fn read(yaml: &str, problems: &mut Vec<String>) -> Fields {
    match serde_yaml_ng::from_str::<Value>(yaml) {
        Ok(Value::Object(map)) => fields(&map, problems),
        Ok(Value::Null) => Fields::default(),
        Ok(_) => {
            problems.push(
                "o frontmatter precisa ser um mapa de campos, e a skill carregou sem eles"
                    .to_owned(),
            );
            Fields::default()
        }
        Err(error) => {
            problems.push(format!(
                "o frontmatter não é um YAML válido, e a skill carregou sem campos: {error}"
            ));
            Fields::default()
        }
    }
}

fn fields(map: &Map<String, Value>, problems: &mut Vec<String>) -> Fields {
    let mut field = Field { map, problems };
    Fields {
        name: field.text("name"),
        description: field.text("description"),
        when_to_use: field.text("when_to_use"),
        user_invocable: field.flag("user-invocable"),
        disable_model_invocation: field.flag("disable-model-invocation"),
        arguments: field.arguments(),
        argument_hint: field.hint(),
        hooks: field.hooks(),
        action: field.action(),
    }
}

/// A leitura dos campos de um mapa, guardando o problema de cada campo com o tipo errado.
struct Field<'a> {
    map: &'a Map<String, Value>,
    problems: &'a mut Vec<String>,
}

impl Field<'_> {
    /// O valor do campo, ou `None` sem ele; com o tipo errado, `None` e um problema.
    fn read<T>(
        &mut self,
        name: &str,
        wanted: &str,
        convert: impl Fn(&Value) -> Option<T>,
    ) -> Option<T> {
        let value = self.map.get(name).filter(|value| !value.is_null())?;
        let converted = convert(value);
        if converted.is_none() {
            self.problems.push(format!(
                "o campo `{name}` do frontmatter precisa ser {wanted} e foi ignorado"
            ));
        }
        converted
    }

    fn text(&mut self, name: &str) -> Option<String> {
        self.read(name, "um texto", |value| value.as_str().map(str::to_owned))
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    }

    fn flag(&mut self, name: &str) -> Option<bool> {
        self.read(name, "true ou false", Value::as_bool)
    }

    /// Os nomes dos argumentos posicionais: uma lista de textos ou um texto separado por espaços.
    fn arguments(&mut self) -> Vec<String> {
        self.read("arguments", "uma lista de textos", |value| match value {
            Value::String(text) => Some(text.split_whitespace().map(str::to_owned).collect()),
            Value::Array(items) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect(),
            _ => None,
        })
        .unwrap_or_default()
    }

    /// A dica de argumentos. Uma dica entre colchetes sem aspas, como `[arquivo]`, o YAML lê como
    /// lista, e ela volta a ser o texto que a pessoa escreveu.
    fn hint(&mut self) -> Option<String> {
        self.read("argument-hint", "um texto", |value| match value {
            Value::String(text) => Some(text.clone()),
            Value::Array(items) => {
                let items: Option<Vec<String>> = items.iter().map(scalar).collect();
                items.map(|items| format!("[{}]", items.join(", ")))
            }
            _ => None,
        })
    }

    fn hooks(&mut self) -> Option<Value> {
        self.read("hooks", "um mapa de eventos", |value| {
            value.is_object().then(|| value.clone())
        })
    }
}

impl Field<'_> {
    /// The role of `metadata.trama-action`. An unknown role, or `metadata` that is not a map, is
    /// ignored with a problem; other keys of `metadata` are the person's own and stay unread.
    fn action(&mut self) -> Option<SkillAction> {
        let metadata = self.read("metadata", "um mapa", |value| value.as_object().cloned())?;
        let action = metadata.get(ACTION_KEY).filter(|value| !value.is_null())?;
        let known = action.as_str().and_then(SkillAction::parse);
        if known.is_none() {
            self.problems.push(format!(
                "the `metadata.{ACTION_KEY}` value {action} is unknown and was ignored; the known \
                 value is `land`"
            ));
        }
        known
    }
}

/// O texto de um valor simples do YAML.
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "frontmatter_tests.rs"]
mod tests;
