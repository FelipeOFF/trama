//! Os campos de uma elicitation de form (H23): o JSON Schema que o agente manda vira uma pergunta
//! por campo, e cada resposta vira um valor do tipo do campo.

use serde_json::{Number, Value};

/// Um campo do formulário.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// O nome do campo, que volta ao agente com o valor.
    pub name: String,
    title: String,
    description: Option<String>,
    required: bool,
    default: Option<Value>,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Text {
        min: Option<u64>,
        max: Option<u64>,
    },
    Number {
        integer: bool,
        min: Option<Number>,
        max: Option<Number>,
    },
    Boolean,
    /// Uma opção entre as do agente.
    Choice(Vec<Choice>),
    /// Várias opções entre as do agente.
    Choices {
        options: Vec<Choice>,
        min: Option<u64>,
        max: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    value: String,
    title: String,
}

/// Os campos do schema, na ordem das propriedades.
pub fn fields(schema: &Value) -> Vec<Field> {
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, property)| Field::new(name, property, required.contains(&name.as_str())))
        .collect()
}

/// O índice de uma escolha de 1 a `count`.
pub fn choice(text: &str, count: usize) -> Result<usize, String> {
    text.parse::<usize>()
        .ok()
        .filter(|number| (1..=count).contains(number))
        .map(|number| number - 1)
        .ok_or_else(|| format!("escolha um número de 1 a {count}"))
}

impl Field {
    fn new(name: &str, property: &Value, required: bool) -> Self {
        Self {
            name: name.to_owned(),
            title: property["title"].as_str().unwrap_or(name).to_owned(),
            description: property["description"].as_str().map(str::to_owned),
            required,
            default: property
                .get("default")
                .filter(|value| !value.is_null())
                .cloned(),
            kind: kind(property),
        }
    }

    /// As linhas antes da pergunta: a descrição e as opções numeradas.
    pub fn header(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.description.iter().cloned().collect();
        if let Kind::Choice(options) | Kind::Choices { options, .. } = &self.kind {
            lines.extend(
                (1..)
                    .zip(options)
                    .map(|(number, option)| format!("  {number}. {}", option.title)),
            );
        }
        lines
    }

    /// A pergunta: o título, o que a resposta precisa ser e o padrão.
    pub fn label(&self) -> String {
        let mut hints = match &self.kind {
            Kind::Text { .. } => Vec::new(),
            Kind::Number { integer: true, .. } => vec!["número inteiro".to_owned()],
            Kind::Number { .. } => vec!["número".to_owned()],
            Kind::Boolean => vec!["s/n".to_owned()],
            Kind::Choice(options) => vec![format!("1-{}", options.len())],
            Kind::Choices { .. } => vec!["números separados por vírgula".to_owned()],
        };
        if !self.required {
            hints.push("opcional".to_owned());
        }
        let mut label = self.title.clone();
        if !hints.is_empty() {
            label = format!("{label} ({})", hints.join(", "));
        }
        if let Some(default) = &self.default {
            label = format!("{label} [{}]", shown(default));
        }
        label
    }

    /// O valor da resposta: numa resposta vazia, o padrão, ou nada num campo opcional.
    pub fn parse(&self, text: &str) -> Result<Option<Value>, String> {
        if !text.is_empty() {
            return self.kind.parse(text).map(Some);
        }
        match (&self.default, self.required) {
            (Some(default), _) => Ok(Some(default.clone())),
            (None, true) => Err("o campo é obrigatório".to_owned()),
            (None, false) => Ok(None),
        }
    }
}

fn kind(property: &Value) -> Kind {
    let number = |integer| Kind::Number {
        integer,
        min: limit(&property["minimum"]),
        max: limit(&property["maximum"]),
    };
    match property["type"].as_str() {
        Some("number") => number(false),
        Some("integer") => number(true),
        Some("boolean") => Kind::Boolean,
        Some("array") => Kind::Choices {
            options: options(&property["items"]),
            min: property["minItems"].as_u64(),
            max: property["maxItems"].as_u64(),
        },
        _ => match options(property) {
            options if options.is_empty() => Kind::Text {
                min: property["minLength"].as_u64(),
                max: property["maxLength"].as_u64(),
            },
            options => Kind::Choice(options),
        },
    }
}

fn limit(value: &Value) -> Option<Number> {
    value.as_number().cloned()
}

/// As opções de um enum: as de `oneOf` ou `anyOf`, com título, senão as de `enum`.
fn options(schema: &Value) -> Vec<Choice> {
    if let Some(titled) = schema["oneOf"]
        .as_array()
        .or_else(|| schema["anyOf"].as_array())
    {
        return titled
            .iter()
            .filter_map(|option| {
                let value = option["const"].as_str()?;
                Some(Choice {
                    value: value.to_owned(),
                    title: option["title"].as_str().unwrap_or(value).to_owned(),
                })
            })
            .collect();
    }
    schema["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|value| Choice {
            value: value.to_owned(),
            title: value.to_owned(),
        })
        .collect()
}

impl Kind {
    fn parse(&self, text: &str) -> Result<Value, String> {
        match self {
            Self::Text { min, max } => text_value(text, *min, *max),
            Self::Number { integer, min, max } => {
                number(text, *integer, min.as_ref(), max.as_ref())
            }
            Self::Boolean => boolean(text),
            Self::Choice(options) => Ok(Value::String(
                options[choice(text, options.len())?].value.clone(),
            )),
            Self::Choices { options, min, max } => choices(text, options, *min, *max),
        }
    }
}

fn text_value(text: &str, min: Option<u64>, max: Option<u64>) -> Result<Value, String> {
    let length = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
    if let Some(min) = min.filter(|min| length < *min) {
        return Err(format!("escreva pelo menos {min} caracteres"));
    }
    if let Some(max) = max.filter(|max| length > *max) {
        return Err(format!("escreva no máximo {max} caracteres"));
    }
    Ok(Value::String(text.to_owned()))
}

fn number(
    text: &str,
    integer: bool,
    min: Option<&Number>,
    max: Option<&Number>,
) -> Result<Value, String> {
    let text = text.replace(',', ".");
    let value = if integer {
        text.parse::<i64>()
            .map(Number::from)
            .map_err(|_| "responda com um número inteiro".to_owned())?
    } else {
        text.parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .ok_or_else(|| "responda com um número".to_owned())?
    };
    let given = value.as_f64().unwrap_or_default();
    if let Some(min) = min.filter(|min| min.as_f64().is_some_and(|min| given < min)) {
        return Err(format!("responda com {min} ou mais"));
    }
    if let Some(max) = max.filter(|max| max.as_f64().is_some_and(|max| given > max)) {
        return Err(format!("responda com {max} ou menos"));
    }
    Ok(Value::Number(value))
}

fn boolean(text: &str) -> Result<Value, String> {
    match text.to_lowercase().as_str() {
        "s" | "sim" | "y" | "yes" | "true" => Ok(Value::Bool(true)),
        "n" | "não" | "nao" | "no" | "false" => Ok(Value::Bool(false)),
        _ => Err("responda s ou n".to_owned()),
    }
}

fn choices(
    text: &str,
    options: &[Choice],
    min: Option<u64>,
    max: Option<u64>,
) -> Result<Value, String> {
    let picked = text
        .split(',')
        .map(|part| choice(part.trim(), options.len()).map(|index| options[index].value.clone()))
        .collect::<Result<Vec<_>, _>>()?;
    let count = u64::try_from(picked.len()).unwrap_or(u64::MAX);
    if let Some(min) = min.filter(|min| count < *min) {
        return Err(format!("escolha pelo menos {min}"));
    }
    if let Some(max) = max.filter(|max| count > *max) {
        return Err(format!("escolha no máximo {max}"));
    }
    Ok(Value::Array(
        picked.into_iter().map(Value::String).collect(),
    ))
}

/// Um valor padrão como a pessoa o lê.
fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(true) => "s".to_owned(),
        Value::Bool(false) => "n".to_owned(),
        Value::Array(items) => items.iter().map(shown).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
