//! O schema das settings (H44): o `settings.schema.json` da raiz do repositório, embutido no
//! binário. É o mesmo arquivo que a pessoa aponta em `$schema` e que o agente lê, e o Trama
//! confere cada arquivo de settings contra ele ao ler.
//!
//! O schema é um JSON Schema 2020-12 restrito às palavras que o Trama confere: `type`, `enum`,
//! `properties`, `additionalProperties`, `propertyNames`, `required`, `items`, `minimum`,
//! `maximum`, `pattern`, `format` só com `regex` ou `date`, `not` e `$ref` para `#/$defs/<nome>`, mais as anotações. O `pattern` usa a sintaxe do
//! crate `regex` do Rust, e a anotação `x-form` diz em palavras a forma que ele pede. Um schema com outra palavra é recusado, para a conferência do Trama não divergir
//! da de um editor. Cada objeto declara `additionalProperties`, e as chaves de primeiro nível
//! declaram o escopo em `x-scope`: `instance`, só no arquivo da instância (H46), ou
//! `instance_and_workspace`; uma chave de dentro pode dizer `workspace`, só lida do arquivo do
//! workspace. Um objeto com `x-unknown: "block"`, como os eventos, os grupos e os
//! hooks de `hooks`, não recusa o arquivo por uma chave que ele não descreve: quem lê a chave deixa
//! de fora só esse objeto, com um aviso (I68 do grill do M4b).
//!
//! O schema confere cada arquivo sozinho: a forma das chaves e dos valores. O que depende das
//! camadas mescladas, como o `command` obrigatório de um agente, fica com quem lê a chave.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};
use trama_core::redaction::Pattern;
use trama_hooks::Provenance;

use super::SettingsError;

/// O schema publicado, como está no repositório.
pub const SCHEMA: &str = include_str!("../../../../settings.schema.json");

/// As palavras que só anotam o schema, sem conferir nada.
const ANNOTATIONS: [&str; 9] = [
    "$schema",
    "$id",
    "title",
    "description",
    "default",
    "x-default",
    "x-form",
    "x-key",
    "x-unknown",
];

/// O único `format` que o Trama confere: uma expressão regular que compila.
const REGEX_FORMAT: &str = "regex";

/// O `format` de uma data local `AAAA-MM-DD` que existe no calendário, como no JSON Schema.
const DATE_FORMAT: &str = "date";

/// Os tipos do JSON Schema.
const TYPES: [&str; 7] = [
    "null", "boolean", "integer", "number", "string", "object", "array",
];

/// Os escopos de uma chave em `x-scope`.
const INSTANCE: &str = "instance";
const INSTANCE_AND_WORKSPACE: &str = "instance_and_workspace";
/// Só no arquivo do workspace, como os membros do workspace virtual (K32): o Trama não a lê do
/// arquivo da instância.
const WORKSPACE: &str = "workspace";

/// O arquivo de onde as settings vêm, que decide as chaves que ele aceita (H46).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// O `settings.json` do diretório da instância: aceita todas as chaves.
    Instance,
    /// O `.trama/settings.json` do workspace: recusa as chaves só da instância.
    Workspace,
}

impl Scope {
    /// De onde vem uma fonte deste arquivo: o da instância é pessoal, e o do workspace chega com o
    /// checkout (I55).
    pub const fn provenance(self) -> Provenance {
        match self {
            Self::Instance => Provenance::Personal,
            Self::Workspace => Provenance::Checkout,
        }
    }
}

/// O schema das settings, conferido: só usa as palavras que o Trama confere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSchema {
    root: Value,
}

static TRAMA: LazyLock<Result<SettingsSchema, String>> = LazyLock::new(|| {
    serde_json::from_str(SCHEMA)
        .map_err(|error| error.to_string())
        .and_then(|root| SettingsSchema::parse(root).map_err(|error| error.to_string()))
});

impl SettingsSchema {
    /// O schema publicado do Trama, [`SCHEMA`].
    pub fn trama() -> Result<&'static Self, SettingsError> {
        TRAMA.as_ref().map_err(|message| SettingsError::Schema {
            message: message.clone(),
        })
    }

    /// Um schema, recusado quando usa uma palavra que o Trama não confere, um `$ref` que não
    /// existe ou um objeto sem `additionalProperties`.
    pub fn parse(root: Value) -> Result<Self, SettingsError> {
        let defs = match root.get("$defs") {
            None => &Map::new(),
            Some(Value::Object(defs)) => defs,
            Some(_) => return Err(schema_error("`$defs` precisa ser um objeto")),
        };
        let lint = Lint { defs };
        lint.node(&root, "#", true).map_err(schema_error)?;
        for (name, def) in defs {
            lint.node(def, &format!("#/$defs/{name}"), false)
                .map_err(schema_error)?;
        }
        Ok(Self { root })
    }

    /// O schema como JSON.
    pub const fn json(&self) -> &Value {
        &self.root
    }

    /// Os problemas de um arquivo de settings: as chaves que o schema não descreve, os valores
    /// fora dele e, no arquivo do workspace, as chaves só da instância. Cada problema aponta a
    /// chave e o arquivo.
    pub fn check(
        &self,
        values: &Map<String, Value>,
        scope: Scope,
        file: &Path,
    ) -> Vec<SettingsError> {
        let mut check = Check {
            schema: self,
            scope,
            file,
            path: Vec::new(),
            problems: Vec::new(),
        };
        check.members(&self.root, values);
        check.problems
    }

    /// Se o schema descreve a chave, dada pelos nomes do caminho até ela.
    pub fn describes(&self, path: &[&str]) -> bool {
        self.node(path).is_some()
    }

    /// A primeira chave do objeto que o schema não descreve, quando o objeto, no caminho `path`,
    /// deixa de fora só a si mesmo por uma chave assim (`x-unknown: "block"`).
    pub(crate) fn unknown_in<'a>(
        &self,
        path: &[&str],
        members: &'a Map<String, Value>,
    ) -> Option<&'a str> {
        let node = self.node(path).filter(|node| blocks(node))?;
        members
            .keys()
            .find(|name| member(node, name).is_none())
            .map(String::as_str)
    }

    /// Se o texto é um valor que a chave aceita.
    // Only the debug check of the keys the code reads uses it, as `settings::shape`.
    #[cfg(debug_assertions)]
    pub(crate) fn accepts_text(&self, path: &[&str], text: &str) -> bool {
        self.node(path)
            .is_some_and(|node| mismatch(node, &Value::String(text.to_owned())).is_none())
    }

    /// O padrão da chave: o `default` do schema, senão o texto do `x-default`.
    pub(crate) fn default_at(&self, path: &[&str]) -> Option<&Value> {
        let (name, parents) = path.split_last()?;
        let child = child(self.node(parents)?, name)?;
        let resolved = self.resolve(child);
        ["default", "x-default"]
            .into_iter()
            .find_map(|keyword| child.get(keyword).or_else(|| resolved.get(keyword)))
    }

    /// O schema da chave, com os `$ref` seguidos. Numa lista, qualquer nome é um item dela.
    fn node(&self, path: &[&str]) -> Option<&Value> {
        path.iter()
            .try_fold(self.resolve(&self.root), |node, name| {
                child(node, name).map(|child| self.resolve(child))
            })
    }

    /// O schema que o `$ref` do nó aponta, ou o próprio nó. Uma definição não aponta outra.
    fn resolve<'a>(&'a self, node: &'a Value) -> &'a Value {
        node.get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .and_then(|name| self.root.get("$defs")?.get(name))
            .unwrap_or(node)
    }
}

fn schema_error(message: impl Into<String>) -> SettingsError {
    SettingsError::Schema {
        message: message.into(),
    }
}

/// Se uma chave que o objeto não descreve deixa de fora só ele, em vez de recusar o arquivo.
fn blocks(node: &Value) -> bool {
    node.get("x-unknown").and_then(Value::as_str) == Some("block")
}

/// O schema do membro `name` de um objeto: o de `properties`, senão o de `additionalProperties`.
fn member<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node.get("properties")
        .and_then(|properties| properties.get(name))
        .or_else(|| {
            node.get("additionalProperties")
                .filter(|extra| extra.is_object())
        })
}

/// O schema do nome dentro do nó: o membro de um objeto ou o item de uma lista.
fn child<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    member(node, name).or_else(|| node.get("items"))
}

/// Por que o valor não serve ao nó, se não serve. Os membros e os itens ficam com quem chama.
fn mismatch(node: &Value, value: &Value) -> Option<String> {
    if let Some(types) = node.get("type")
        && !types_of(types).any(|name| has_type(value, name))
    {
        return Some(format!("precisa ser {}", expected(types_of(types))));
    }
    if let Some(Value::Array(values)) = node.get("enum")
        && !values.contains(value)
    {
        let names: Vec<String> = values
            .iter()
            .filter(|value| !value.is_null())
            .map(|value| format!("`{}`", text(value)))
            .collect();
        return Some(format!("precisa ser {}", names.join(" ou ")));
    }
    let minimum = node.get("minimum").and_then(Value::as_f64);
    if let (Some(minimum), Some(number)) = (minimum, value.as_f64())
        && number < minimum
    {
        return Some(format!("precisa ser no mínimo {}", text(&node["minimum"])));
    }
    let maximum = node.get("maximum").and_then(Value::as_f64);
    if let (Some(maximum), Some(number)) = (maximum, value.as_f64())
        && number > maximum
    {
        return Some(format!("precisa ser no máximo {}", text(&node["maximum"])));
    }
    if let Some(refused) = node.get("not")
        && mismatch(refused, value).is_none()
    {
        return Some(refusal(refused));
    }
    if let Some(text) = value.as_str() {
        return text_mismatch(node, text);
    }
    if let (Some(Value::Array(required)), Value::Object(members)) = (node.get("required"), value) {
        return required
            .iter()
            .filter_map(Value::as_str)
            .find(|name| !members.contains_key(*name))
            .map(|name| format!("falta a chave `{name}`"));
    }
    None
}

/// Por que um valor que o schema do `not` aceita não serve: os valores do `enum` dele são
/// reservados.
fn refusal(refused: &Value) -> String {
    match refused.get("enum").and_then(Value::as_array) {
        Some(values) => {
            let names: Vec<String> = values
                .iter()
                .filter(|value| !value.is_null())
                .map(|value| format!("`{}`", text(value)))
                .collect();
            let listed = match names.split_last() {
                Some((last, [])) => last.clone(),
                Some((last, rest)) => format!("{} ou {last}", rest.join(", ")),
                None => String::new(),
            };
            format!("não pode ser {listed}, que são reservados")
        }
        None => "não vale".to_owned(),
    }
}

/// Por que o texto não serve ao `pattern` ou ao `format` do nó, se não serve.
fn text_mismatch(node: &Value, text: &str) -> Option<String> {
    if let Some(pattern) = node.get("pattern").and_then(Value::as_str)
        && !Regex::new(pattern).is_ok_and(|regex| regex.is_match(text))
    {
        let form = node.get("x-form").and_then(Value::as_str).map_or_else(
            || format!("casar com `{pattern}`"),
            |form| format!("ser {form}"),
        );
        return Some(format!("precisa {form}"));
    }
    match node.get("format").and_then(Value::as_str) {
        Some(REGEX_FORMAT) => Pattern::check_regex(text)
            .err()
            .map(|error| error.to_string()),
        Some(DATE_FORMAT) => text
            .parse::<jiff::civil::Date>()
            .is_err()
            .then(|| "precisa ser uma data que existe no calendário".to_owned()),
        _ => None,
    }
}

fn types_of(types: &Value) -> impl Iterator<Item = &str> {
    let list: &[Value] = match types {
        Value::Array(list) => list,
        single => std::slice::from_ref(single),
    };
    list.iter().filter_map(Value::as_str)
}

fn has_type(value: &Value, name: &str) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "string" => value.is_string(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        _ => false,
    }
}

/// Os tipos esperados, em palavras, sem o `null`, que só apaga a chave.
fn expected<'a>(types: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = types
        .filter_map(|name| match name {
            "boolean" => Some("true ou false"),
            "integer" => Some("um número inteiro"),
            "number" => Some("um número"),
            "string" => Some("um texto"),
            "object" => Some("um objeto"),
            "array" => Some("uma lista"),
            _ => None,
        })
        .collect();
    names.join(" ou ")
}

/// O valor como aparece numa mensagem: o texto sem aspas, o resto em JSON.
fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// A conferência de um arquivo, com o caminho até o valor conferido.
struct Check<'a> {
    schema: &'a SettingsSchema,
    scope: Scope,
    file: &'a Path,
    path: Vec<String>,
    problems: Vec<SettingsError>,
}

impl Check<'_> {
    fn value(&mut self, node: &Value, value: &Value) {
        let node = self.schema.resolve(node);
        if let Some(message) = mismatch(node, value) {
            self.problem(message);
            return;
        }
        match (value, node.get("items")) {
            (Value::Object(members), _) => self.members(node, members),
            (Value::Array(items), Some(item)) => {
                for (index, value) in items.iter().enumerate() {
                    self.path.push(index.to_string());
                    self.value(item, value);
                    self.path.pop();
                }
            }
            _ => {}
        }
    }

    fn members(&mut self, node: &Value, members: &Map<String, Value>) {
        for (name, value) in members {
            if let Some(message) = node
                .get("propertyNames")
                .and_then(|names| mismatch(names, &Value::String(name.clone())))
            {
                self.path.push(name.clone());
                self.problem(format!("o nome {message}"));
                self.path.pop();
                continue;
            }
            let Some(child) = member(node, name) else {
                if !blocks(node) {
                    self.unknown(node, name);
                }
                continue;
            };
            self.path.push(name.clone());
            if self.refused_here(child) {
                self.problem(
                    "a chave só vale nas settings da instância, não nas do workspace; tire-a \
                     deste arquivo"
                        .to_owned(),
                );
            } else {
                self.value(child, value);
            }
            self.path.pop();
        }
    }

    /// Uma chave que o objeto não tem: como o serde, o problema aponta o objeto e diz a chave,
    /// com as que ele tem. Na raiz, aponta a própria chave.
    fn unknown(&mut self, node: &Value, name: &str) {
        let mut names: Vec<String> = node
            .get("properties")
            .and_then(Value::as_object)
            .map(|properties| properties.keys().map(|name| format!("`{name}`")).collect())
            .unwrap_or_default();
        names.sort_unstable();
        let valid = names.join(", ");
        if self.path.is_empty() {
            self.path.push(name.to_owned());
            self.problem(format!("a chave não existe; as que valem são {valid}"));
            self.path.pop();
        } else {
            self.problem(format!(
                "a chave `{name}` não existe; as que valem são {valid}"
            ));
        }
    }

    /// Se a chave é só da instância e o arquivo é o do workspace (H46).
    fn refused_here(&self, node: &Value) -> bool {
        self.scope == Scope::Workspace
            && node.get("x-scope").and_then(Value::as_str) == Some(INSTANCE)
    }

    fn problem(&mut self, message: String) {
        self.problems.push(SettingsError::Invalid {
            key: self.path.join("."),
            file: Some(self.file.to_path_buf()),
            message,
        });
    }
}

/// A conferência do próprio schema.
struct Lint<'a> {
    defs: &'a Map<String, Value>,
}

impl Lint<'_> {
    fn node(&self, node: &Value, at: &str, root: bool) -> Result<(), String> {
        let Value::Object(keywords) = node else {
            return Err(format!("{at} precisa ser um objeto"));
        };
        for (keyword, value) in keywords {
            if (root && keyword == "$defs") || ANNOTATIONS.contains(&keyword.as_str()) {
                continue;
            }
            self.keyword(keyword, value, &format!("{at}/{keyword}"))?;
        }
        if keywords.contains_key("$ref") && keywords.keys().any(|keyword| asserts(keyword)) {
            return Err(format!("{at} junta `$ref` com outras conferências"));
        }
        let object = keywords
            .get("type")
            .is_some_and(|types| types_of(types).any(|name| name == "object"));
        if object && !keywords.contains_key("additionalProperties") {
            return Err(format!("{at} precisa declarar `additionalProperties`"));
        }
        Ok(())
    }

    fn keyword(&self, keyword: &str, value: &Value, at: &str) -> Result<(), String> {
        match keyword {
            "$ref" => self.reference(value, at),
            "additionalProperties" if value == &Value::Bool(false) => Ok(()),
            "items" | "additionalProperties" | "propertyNames" | "not" => {
                self.node(value, at, false)
            }
            "properties" => self.properties(value, at),
            _ => match leaf(keyword, value) {
                Some(true) => Ok(()),
                Some(false) => Err(format!("{at} não vale")),
                None => Err(format!("{at}: o Trama não confere a palavra `{keyword}`")),
            },
        }
    }

    fn reference(&self, value: &Value, at: &str) -> Result<(), String> {
        let name = value
            .as_str()
            .and_then(|text| text.strip_prefix("#/$defs/"));
        match name.and_then(|name| self.defs.get(name)) {
            Some(def) if def.get("$ref").is_none() => Ok(()),
            Some(_) => Err(format!("{at} aponta uma definição que aponta outra")),
            None => Err(format!("{at} não aponta uma definição de `$defs`")),
        }
    }

    fn properties(&self, value: &Value, at: &str) -> Result<(), String> {
        let Value::Object(properties) = value else {
            return Err(format!("{at} precisa ser um objeto"));
        };
        properties
            .iter()
            .try_for_each(|(name, node)| self.node(node, &format!("{at}/{name}"), false))
    }
}

/// Se o valor de uma palavra que não leva a outro schema vale; `None` numa palavra que o Trama
/// não confere.
fn leaf(keyword: &str, value: &Value) -> Option<bool> {
    match keyword {
        "type" => Some(types_of(value).all(|name| TYPES.contains(&name))),
        "enum" => Some(value.is_array()),
        "minimum" | "maximum" => Some(value.is_number()),
        "pattern" => Some(
            value
                .as_str()
                .is_some_and(|pattern| Regex::new(pattern).is_ok()),
        ),
        "format" => Some(matches!(value.as_str(), Some(REGEX_FORMAT | DATE_FORMAT))),
        "required" => Some(
            value
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string)),
        ),
        "x-scope" => {
            Some([INSTANCE, INSTANCE_AND_WORKSPACE, WORKSPACE].contains(&text(value).as_str()))
        }
        _ => None,
    }
}

/// Se a palavra confere o valor, e não só o anota.
fn asserts(keyword: &str) -> bool {
    keyword != "$ref" && !ANNOTATIONS.contains(&keyword) && keyword != "x-scope"
}
