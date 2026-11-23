//! `trama_settings`: o agente nativo lê e muda as settings do Trama pela pessoa (H45), como a tool
//! de settings da referência, sobre caminhos JSON Pointer.
//!
//! `schema` devolve o schema e a documentação; `get`, o valor efetivo e de onde ele vem, ou o de um
//! arquivo; `set` e `unset` mudam o arquivo de um escopo. Cada mudança é conferida antes de
//! gravar, contra o schema e como um turno leria as settings, e a gravação é atômica e não perde
//! a escrita de outro processo ([`super::settings_file`]). Os valores que podem trazer um token
//! voltam redigidos: os headers dos providers, o ambiente e os argumentos dos agentes, os headers,
//! o ambiente e os argumentos dos servidores MCP e a parte `usuário:senha` de qualquer URL.
//!
//! A tool só existe no turno de provider: um agente externo edita os arquivos pelas próprias
//! tools. A mudança vale na hora, a partir da próxima rodada do turno, porque cada rodada relê as
//! settings (H53).
//!
//! O [`SettingsAccess`] também confere as settings depois de uma edição do `edit_file` ou do
//! `apply_patch` num arquivo de settings da thread, e os problemas voltam ao modelo no resultado
//! dela.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use trama_llm::ToolDefinition;

use super::pointer::Pointer;
use super::settings_file::{self, blocking};
use super::{Tool, ToolContext, ToolFuture, ToolOutput, parse};
use crate::runtime::Inner;
use crate::settings::{self, Origin};
use crate::{Settings, SettingsSchema, SettingsScope, settings_check};

pub const NAME: &str = "trama_settings";

/// O que a leitura mostra no lugar de um valor que pode trazer um token.
const REDACTED: &str = "[redacted]";

/// A documentação das settings, embutida como o schema.
const DOCUMENTATION: &str = include_str!("../../../../docs/settings.md");

/// O começo e o fim da tabela de chaves da documentação, que repete o schema.
const TABLE: (&str, &str) = ("<!-- chaves:início -->", "<!-- chaves:fim -->");

const TAKES_EFFECT: &str = "The change takes effect right away, from the next round of this turn.";

const DESCRIPTION: &str = "Reads and changes the person's Trama settings: the JSON file of the \
instance and the one of the workspace. Use it only when the person asks to see or change a \
setting. Each call is one operation:\n\
- {\"op\":\"schema\"}: the schema, with each key's type, default, scope and effect, the \
documentation and where the files are. Read it before changing a setting.\n\
- {\"op\":\"get\",\"path\":\"/sandbox/enabled\"}: the effective value and where it comes from: \
the instance file, the workspace file, a CLI flag or the default. With `scope`, the value in that \
file only. The path \"\" returns everything the files and flags set.\n\
- {\"op\":\"set\",\"path\":\"/terminal/max_timeout_ms\",\"value\":600000,\"scope\":\"instance\"}: \
writes the value in the file of the scope, replacing what was there and creating the missing \
parent objects. Send objects and lists as JSON, not as strings. A null value deletes the key \
from the merge, so the default applies even over the instance file.\n\
- {\"op\":\"unset\",\"path\":\"/sandbox/enabled\",\"scope\":\"workspace\"}: removes the key from \
the file of the scope, so the value comes from the other file or the default.\n\
Paths are RFC 6901 JSON Pointers. The instance file applies to every workspace; the workspace \
file overrides it key by key and is versioned with the workspace, so nothing personal goes \
there. Every change is checked before anything is written: an invalid value, a key the schema \
does not have or a key only the instance file takes is refused. Secrets never go in the \
settings: API keys and logins are stored with `trama auth login`, and the other secrets with \
`trama secret set NAME`; `/secrets/NAME` only holds the description, the redaction and the \
released workspaces of each one. Provider and MCP server header values, the environment \
variables (also those of a remote environment) and each argument of an agent or of an MCP server come back as `[redacted]`, and so \
does the \
`user:password` part of any URL, with the rest of the URL shown; set each one by its own path, \
with the real value. A change takes effect right away, from the next round of this turn. Do not \
read or edit the settings files with other tools.";

/// O que a tool enxerga das settings do turno: o runtime, com os arquivos da instância e as
/// settings dadas na hora, e a raiz do workspace da thread.
#[derive(Debug, Clone)]
pub struct SettingsAccess {
    inner: Arc<Inner>,
    workspace_root: Option<PathBuf>,
}

impl SettingsAccess {
    pub const fn new(inner: Arc<Inner>, workspace_root: Option<PathBuf>) -> Self {
        Self {
            inner,
            workspace_root,
        }
    }

    /// Os arquivos de settings da thread, do que vale menos para o que vale mais.
    fn files(&self) -> Vec<(SettingsScope, PathBuf)> {
        self.inner.settings_files(self.workspace_root.as_deref())
    }

    /// O arquivo do escopo.
    fn file(&self, scope: SettingsScope) -> Result<PathBuf, String> {
        self.files()
            .into_iter()
            .find_map(|(each, file)| (each == scope).then_some(file))
            .ok_or_else(|| {
                "This thread has no workspace, so it has no workspace settings file.".to_owned()
            })
    }

    /// Os problemas das settings depois de uma edição que tocou um arquivo de settings da thread,
    /// para o modelo corrigir na mesma rodada (H53). `None` quando a edição não tocou nenhum ou as
    /// settings valem.
    pub async fn edited(&self, touched: &[PathBuf]) -> Option<String> {
        let files = self.files();
        let real = |file: &Path| std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        if !files.iter().any(|(_, file)| touched.contains(&real(file))) {
            return None;
        }
        let problems: Vec<String> =
            match settings_check::check(&self.inner, self.workspace_root.as_deref()).await {
                Ok(check) => check.problems.iter().map(ToString::to_string).collect(),
                Err(error) => vec![error.to_string()],
            };
        if problems.is_empty() {
            return None;
        }
        let listed: Vec<String> = problems
            .iter()
            .map(|problem| format!("- {problem}"))
            .collect();
        Some(format!(
            "The settings check found problems after this edit. Until they are fixed, Trama keeps \
             using the last valid version of a settings file that does not hold:\n{}",
            listed.join("\n")
        ))
    }

    /// As settings de cada arquivo, lidas agora.
    async fn read(&self) -> Result<Vec<(SettingsScope, PathBuf, Map<String, Value>)>, String> {
        let files = self.files();
        blocking(move || {
            files
                .into_iter()
                .map(|(scope, file)| {
                    settings_file::read(&file).map(|snapshot| (scope, file, snapshot.values))
                })
                .collect()
        })
        .await
    }
}

pub struct TramaSettings;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    op: Op,
    path: Option<String>,
    scope: Option<FileScope>,
    #[serde(default, deserialize_with = "present")]
    value: Option<Value>,
}

/// O `value` que veio, inclusive `null`; o que falta fica `None`.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Op {
    Schema,
    Get,
    Set,
    Unset,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FileScope {
    Instance,
    Workspace,
}

impl From<FileScope> for SettingsScope {
    fn from(scope: FileScope) -> Self {
        match scope {
            FileScope::Instance => Self::Instance,
            FileScope::Workspace => Self::Workspace,
        }
    }
}

const fn scope_name(scope: SettingsScope) -> &'static str {
    match scope {
        SettingsScope::Instance => "instance",
        SettingsScope::Workspace => "workspace",
    }
}

impl Tool for TramaSettings {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_owned(),
            description: DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "op": {
                        "enum": ["schema", "get", "set", "unset"],
                        "description": "The operation.",
                    },
                    "path": {
                        "type": "string",
                        "description": "The setting, as an RFC 6901 JSON Pointer such as \
                                        `/compaction/method`. Required for set and unset; get \
                                        defaults to \"\", every setting.",
                    },
                    "scope": {
                        "enum": ["instance", "workspace"],
                        "description": "The settings file: the instance's or the workspace's. \
                                        Required for set and unset; for get, reads that file \
                                        only.",
                    },
                    "value": {
                        "type": ["string", "number", "integer", "boolean", "object", "array",
                                 "null"],
                        "description": "Required for set: the JSON value itself, matching the \
                                        setting's schema.",
                    },
                },
                "required": ["op"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        let op = input["op"].as_str().unwrap_or_default();
        let path = input["path"].as_str().unwrap_or_default();
        match input["scope"].as_str() {
            Some(scope) => format!("{op} {path} ({scope})"),
            None => format!("{op} {path}").trim_end().to_owned(),
        }
    }

    /// O `schema` vai inteiro, porque o modelo precisa dele todo antes de mudar uma setting; as
    /// outras operações devolvem pouco.
    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(call(input, context).await) })
    }
}

async fn call(input: Value, context: ToolContext) -> Result<String, String> {
    let input: Input = parse(input)?;
    let access = context
        .settings
        .ok_or("The Trama settings are unavailable in this turn.")?;
    if input.value.is_some() && !matches!(input.op, Op::Set) {
        return Err("Only `set` takes a `value`.".to_owned());
    }
    match input.op {
        Op::Schema => schema(&access),
        Op::Get => get(&access, &input).await,
        Op::Set | Op::Unset => change(&access, input).await,
    }
}

/// O schema, a documentação sem a tabela que repete o schema e os arquivos.
fn schema(access: &SettingsAccess) -> Result<String, String> {
    let schema = SettingsSchema::trama().map_err(|error| error.to_string())?;
    let files: Vec<String> = access
        .files()
        .iter()
        .map(|(scope, file)| format!("- {}: {}", scope_name(*scope), file.display()))
        .collect();
    Ok(format!(
        "Settings files, from the weakest to the strongest:\n{}\n\n\
         Documentation:\n\n{}\n\n\
         Schema (JSON Schema 2020-12; `x-scope` says which files take a key, and `x-default` \
         describes a default that is not a fixed value):\n{}",
        files.join("\n"),
        documentation(),
        schema.json()
    ))
}

fn documentation() -> String {
    let (start, end) = TABLE;
    match (
        DOCUMENTATION.split_once(start),
        DOCUMENTATION.split_once(end),
    ) {
        (Some((before, _)), Some((_, after))) => {
            format!("{before}(The table of keys is the schema below.){after}")
        }
        _ => DOCUMENTATION.to_owned(),
    }
    .trim()
    .to_owned()
}

async fn get(access: &SettingsAccess, input: &Input) -> Result<String, String> {
    let pointer = Pointer::parse(input.path.as_deref().unwrap_or_default())?;
    let schema = SettingsSchema::trama().map_err(|error| error.to_string())?;
    let names: Vec<&str> = pointer.names().iter().map(String::as_str).collect();
    if !pointer.is_root() && !schema.describes(&names) {
        return Err(format!(
            "The schema does not describe `{pointer}`; call `schema` for the settings that \
             exist."
        ));
    }
    let files = access.read().await?;
    let shown = match input.scope {
        Some(scope) => in_file(files, scope.into(), &pointer)?,
        None => effective(access, files, &pointer, schema.default_at(&names)),
    };
    serde_json::to_string_pretty(&shown).map_err(|error| error.to_string())
}

/// O valor do caminho no arquivo do escopo, sem as outras camadas.
fn in_file(
    files: Vec<(SettingsScope, PathBuf, Map<String, Value>)>,
    scope: SettingsScope,
    pointer: &Pointer,
) -> Result<Value, String> {
    let (file, values) = files
        .into_iter()
        .find_map(|(each, file, values)| (each == scope).then_some((file, values)))
        .ok_or("This thread has no workspace, so it has no workspace settings file.")?;
    let value = if pointer.is_root() {
        Some(Value::Object(values))
    } else {
        pointer.get(&values).cloned()
    };
    Ok(json!({
        "path": pointer.to_string(),
        "scope": scope_name(scope),
        "file": file,
        "set": value.is_some(),
        "value": value.map(|value| redacted(pointer.names(), value)),
    }))
}

/// O valor efetivo do caminho e de onde ele vem: o arquivo mais forte que o define, uma setting
/// dada na hora, como uma flag do CLI, ou o padrão do schema.
fn effective(
    access: &SettingsAccess,
    files: Vec<(SettingsScope, PathBuf, Map<String, Value>)>,
    pointer: &Pointer,
    default: Option<&Value>,
) -> Value {
    let settings = access.inner.given(Settings::from_files(files));
    let merged = settings.merged();
    if pointer.is_root() {
        return json!({
            "path": "",
            "value": redacted(&[], Value::Object(merged)),
            "note": "Only what the settings files and the CLI flags set; every other key has \
                     its default.",
        });
    }
    let Some(value) = pointer.get(&merged).cloned() else {
        return json!({
            "path": pointer.to_string(),
            "source": "default",
            "default": default,
        });
    };
    let origin = settings.origin_of(|values| pointer.get(values).is_some_and(|v| !v.is_null()));
    let (source, file) = match origin {
        Some(Origin::File(scope, file)) => (scope_name(scope), Some(file)),
        _ => ("cli_flag", None),
    };
    json!({
        "path": pointer.to_string(),
        "value": redacted(pointer.names(), value),
        "source": source,
        "file": file,
    })
}

/// O `set` ou o `unset` no arquivo do escopo, conferido antes de gravar.
async fn change(access: &SettingsAccess, input: Input) -> Result<String, String> {
    let pointer = Pointer::parse(input.path.as_deref().unwrap_or_default())?;
    let (Some(scope), false) = (input.scope.map(SettingsScope::from), pointer.is_root()) else {
        return Err("`set` and `unset` need a `scope` and a `path` below the root.".to_owned());
    };
    let value = match (input.op, input.value) {
        (Op::Set, None) => return Err("`set` needs a `value`.".to_owned()),
        (_, value) => value,
    };
    if let Some(at) = value
        .as_ref()
        .and_then(|value| placeholder(&pointer, value))
    {
        return Err(format!(
            "`{at}` holds the `{REDACTED}` placeholder that `get` shows instead of the value; \
             set each header, variable, argument or URL by its own path, with the real value."
        ));
    }
    let file = access.file(scope)?;
    let edit = Edit {
        access,
        scope,
        file: &file,
        pointer: &pointer,
        value: value.as_ref(),
    };
    settings_file::update(file.clone(), |values| edit.apply(values)).await?;
    let done = match value {
        Some(value) => format!(
            "Set `{pointer}` to {} in the {} settings file {}.",
            redacted(pointer.names(), value),
            scope_name(scope),
            file.display()
        ),
        None => format!(
            "Removed `{pointer}` from the {} settings file {}.",
            scope_name(scope),
            file.display()
        ),
    };
    Ok(format!("{done} {TAKES_EFFECT}"))
}

/// Uma mudança num arquivo de settings: `value` no caminho, ou o caminho tirado sem ele.
struct Edit<'a> {
    access: &'a SettingsAccess,
    scope: SettingsScope,
    file: &'a Path,
    pointer: &'a Pointer,
    value: Option<&'a Value>,
}

impl Edit<'_> {
    /// As settings do arquivo com a mudança, se elas continuam valendo.
    async fn apply(&self, mut values: Map<String, Value>) -> Result<Map<String, Value>, String> {
        match self.value {
            Some(value) => self.pointer.set(&mut values, value.clone())?,
            None => {
                self.pointer.unset(&mut values)?;
            }
        }
        let schema = SettingsSchema::trama().map_err(|error| error.to_string())?;
        let problems = settings::problems(schema, &values, self.scope, self.file);
        if !problems.is_empty() {
            return Err(refused(problems.iter().map(ToString::to_string)));
        }
        let mut files = self.access.read().await?;
        for (scope, _, file) in &mut files {
            if *scope == self.scope {
                file.clone_from(&values);
            }
        }
        let settings = self.access.inner.given(Settings::from_files(files));
        let problems = settings_check::merged(&self.access.inner, &settings)
            .await
            .map_err(|error| error.to_string())?;
        if !problems.is_empty() {
            return Err(refused(problems.iter().map(ToString::to_string)));
        }
        Ok(values)
    }
}

fn refused(problems: impl Iterator<Item = String>) -> String {
    let listed: Vec<String> = problems.map(|problem| format!("- {problem}")).collect();
    format!(
        "Nothing was written: the change would leave the settings invalid.\n{}",
        listed.join("\n")
    )
}

/// Se o caminho é de um valor que pode trazer um token: o de um header de provider, o de uma
/// variável de ambiente de um agente ou de um ambiente remoto, o de um argumento de agente, e os
/// mesmos de um servidor MCP (H55).
fn sensitive(names: &[String]) -> bool {
    match names {
        [section, _, field, _] => matches!(
            (section.as_str(), field.as_str()),
            ("providers", "headers") | ("agents" | "environments", "env") | ("agents", "args")
        ),
        [section, servers, _, field, _] => matches!(
            (section.as_str(), servers.as_str(), field.as_str()),
            ("mcp", "servers", "headers" | "env" | "args")
        ),
        _ => false,
    }
}

/// Se o caminho é o de um argumento de servidor MCP.
fn mcp_argument(names: &[String]) -> bool {
    matches!(names, [section, servers, _, field, _]
        if (section.as_str(), servers.as_str(), field.as_str()) == ("mcp", "servers", "args"))
}

/// O valor do caminho `at` com os valores que podem trazer um token trocados por [`REDACTED`].
fn redacted(at: &[String], value: Value) -> Value {
    redacting(at, value, sensitive)
}

/// O valor do caminho `at` como o aviso de mudança nas settings o mostra (I72): redigido como na
/// leitura, menos os `args` dos servidores MCP, para a pessoa ver o comando que vai rodar. Neles,
/// como no `command`, só sai o `usuário:senha` das URLs; os segredos conhecidos saem depois, pelo
/// cofre ([`crate::secrets::Secrets::settings_change`]).
pub fn noticed(at: &[String], value: Value) -> Value {
    redacting(at, value, |names| sensitive(names) && !mcp_argument(names))
}

/// O valor do caminho `at` com os textos dos caminhos `sensitive` trocados por [`REDACTED`] e,
/// nos outros, só o `usuário:senha` das URLs.
fn redacting(at: &[String], value: Value, sensitive: fn(&[String]) -> bool) -> Value {
    let inner = |name: &str| [at, &[name.to_owned()]].concat();
    match value {
        Value::String(_) if sensitive(at) => Value::String(REDACTED.to_owned()),
        Value::String(text) => Value::String(without_userinfo(text)),
        Value::Object(members) => Value::Object(
            members
                .into_iter()
                .map(|(name, value)| {
                    let value = redacting(&inner(&name), value, sensitive);
                    (name, value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .enumerate()
                .map(|(index, value)| redacting(&inner(&index.to_string()), value, sensitive))
                .collect(),
        ),
        other => other,
    }
}

/// Onde está o `usuário:senha` de cada URL no texto: entre o `://` do esquema e o último `@`
/// antes do caminho, da query ou do fragmento. Vazio quando o texto não tem nenhum, e com um
/// trecho por URL quando ele tem várias.
fn userinfos(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    for (mark, _) in text.match_indices("://") {
        let first = bytes[..mark]
            .iter()
            .rposition(|byte| !byte.is_ascii_alphanumeric() && !matches!(byte, b'+' | b'-' | b'.'))
            .map_or(0, |index| index + 1);
        let mut chars = text[first..mark].chars();
        let is_scheme = chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic());
        if !is_scheme {
            continue;
        }
        let start = mark + "://".len();
        let authority = text[start..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        if let Some(end) = authority.rfind('@').filter(|end| *end > 0) {
            found.push(start..start + end);
        }
    }
    found
}

/// O texto com o `usuário:senha` de cada URL trocado por [`REDACTED`], e o resto delas como está.
pub fn without_userinfo(mut text: String) -> String {
    for range in userinfos(&text).into_iter().rev() {
        text.replace_range(range, REDACTED);
    }
    text
}

/// O primeiro caminho, dentro de `value` posto no `pointer`, de um valor redigido que a leitura
/// devolveu: gravá-lo trocaria o valor escondido pelo marcador.
fn placeholder(pointer: &Pointer, value: &Value) -> Option<String> {
    fn inside(at: &mut Vec<String>, name: String, value: &Value) -> Option<String> {
        at.push(name);
        let found = find(at, value);
        at.pop();
        found
    }
    fn find(at: &mut Vec<String>, value: &Value) -> Option<String> {
        match value {
            Value::String(text)
                if (text == REDACTED && sensitive(at))
                    || userinfos(text)
                        .iter()
                        .any(|range| text[range.clone()] == *REDACTED) =>
            {
                Some(Pointer::from(at.clone()).to_string())
            }
            Value::Object(members) => members
                .iter()
                .find_map(|(name, value)| inside(at, name.clone(), value)),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .find_map(|(index, value)| inside(at, index.to_string(), value)),
            _ => None,
        }
    }
    find(&mut pointer.names().to_vec(), value)
}
