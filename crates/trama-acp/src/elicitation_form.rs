//! Fields and typed answers for ACP and MCP elicitation forms (H23, I37).

use serde_json::{Number, Value};

/// Um campo do formulário.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// O nome do campo, que volta ao agente com o valor.
    pub name: String,
    title: String,
    description: Option<String>,
    required: bool,
    default: Option<Value>,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Text {
        min: Option<u64>,
        max: Option<u64>,
        format: Option<Format>,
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

/// Um `format` de texto do schema de elicitation do MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Email,
    Uri,
    Date,
    DateTime,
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

    /// The name shown to the person.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// A field label including whether it is required and what will be used if left blank.
    pub fn caption(&self) -> String {
        match (&self.default, self.required) {
            (Some(default), _) => format!("{} (default: {default})", self.title),
            (None, true) => format!("{} (required)", self.title),
            (None, false) => self.title.clone(),
        }
    }

    /// The input format when the field is displayed as a text box.
    pub const fn input_hint(&self) -> &'static str {
        match &self.kind {
            Kind::Text {
                format: Some(Format::Email),
                ..
            } => "name@example.com",
            Kind::Text {
                format: Some(Format::Uri),
                ..
            } => "https://example.com",
            Kind::Text {
                format: Some(Format::Date),
                ..
            } => "YYYY-MM-DD",
            Kind::Text {
                format: Some(Format::DateTime),
                ..
            } => "YYYY-MM-DDThh:mm:ss±hh:mm",
            Kind::Text { format: None, .. } => "",
            Kind::Number { integer: true, .. } => "Enter a whole number",
            Kind::Number { .. } => "Enter a number",
            Kind::Boolean => "Enter yes or no",
            Kind::Choice(_) => "Enter an option number",
            Kind::Choices { .. } => "Enter option numbers separated by commas",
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
            Kind::Text { format, .. } => format
                .iter()
                .map(|format| format.hint().to_owned())
                .collect(),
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
                format: property["format"].as_str().and_then(Format::of),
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
            Self::Text { min, max, format } => {
                let value = text_value(text, *min, *max)?;
                match format {
                    Some(format) if !format.fits(text) => Err(format.error().to_owned()),
                    _ => Ok(value),
                }
            }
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

impl Format {
    fn of(name: &str) -> Option<Self> {
        match name {
            "email" => Some(Self::Email),
            "uri" => Some(Self::Uri),
            "date" => Some(Self::Date),
            "date-time" => Some(Self::DateTime),
            _ => None,
        }
    }

    /// O que a resposta precisa ser, na pergunta.
    const fn hint(self) -> &'static str {
        match self {
            Self::Email => "e-mail",
            Self::Uri => "URI",
            Self::Date => "AAAA-MM-DD",
            Self::DateTime => "AAAA-MM-DDTHH:MM:SS com o fuso",
        }
    }

    const fn error(self) -> &'static str {
        match self {
            Self::Email => "escreva um e-mail, como nome@exemplo.com",
            Self::Uri => "escreva um URI com o esquema, como https://exemplo.com",
            Self::Date => "escreva uma data no formato AAAA-MM-DD, como 2026-11-21",
            Self::DateTime => {
                "escreva uma data e hora no formato AAAA-MM-DDTHH:MM:SS com o fuso, como \
                 2026-11-21T14:30:00-03:00"
            }
        }
    }

    fn fits(self, text: &str) -> bool {
        match self {
            Self::Email => email(text),
            Self::Uri => uri(text),
            Self::Date => full_date(text) && text.parse::<jiff::civil::Date>().is_ok(),
            Self::DateTime => date_time(text) && text.parse::<jiff::Timestamp>().is_ok(),
        }
    }
}

/// Um e-mail: um nome e um domínio com ponto, separados por um `@`, sem espaços.
fn email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && !domain.contains('@')
        && !text.chars().any(char::is_whitespace)
        && domain.split('.').count() > 1
        && domain.split('.').all(|label| !label.is_empty())
}

/// Um URI (RFC 3986): o esquema, que começa com letra, um `:` e o resto, sem espaços.
fn uri(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let mut characters = scheme.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        })
        && !rest.is_empty()
        && !text
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

/// O formato `AAAA-MM-DD` de uma data do RFC 3339, sem conferir se o dia existe.
fn full_date(text: &str) -> bool {
    text.len() == 10
        && text.char_indices().all(|(index, character)| match index {
            4 | 7 => character == '-',
            _ => character.is_ascii_digit(),
        })
}

/// O começo `AAAA-MM-DDTHH:MM:SS` de uma data e hora do RFC 3339, sem conferir o resto.
fn date_time(text: &str) -> bool {
    text.get(..10).is_some_and(full_date)
        && text.len() > 19
        && text.get(10..19).is_some_and(|clock| {
            clock.char_indices().all(|(index, character)| match index {
                0 => matches!(character, 'T' | 't'),
                3 | 6 => character == ':',
                _ => character.is_ascii_digit(),
            })
        })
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
#[path = "elicitation_form_tests.rs"]
mod tests;
