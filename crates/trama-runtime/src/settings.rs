//! As settings da instância e do workspace (H31).
//!
//! O `settings.json` do diretório da instância vale para todas as threads, e o
//! `.trama/settings.json` da raiz do workspace sobrescreve chave por chave: um objeto se mescla
//! com o de baixo, e qualquer outro valor o substitui, inclusive `null`, que apaga a chave. Os
//! valores dados na hora, como as flags do CLI, passam na frente dos dois arquivos.
//!
//! Uma chave é o caminho até o valor, com os nomes separados por ponto, como `sandbox.enabled`.
//!
//! Cada arquivo é conferido contra o [`SettingsSchema`] ao ser lido (H44, H46): uma chave que o
//! schema não descreve, um valor fora dele ou uma chave só da instância no arquivo do workspace
//! recusa o arquivo, com a chave e o arquivo. Um provider da M3a com `api`, `preset` ou `headers`,
//! que só valem num provider custom, também recusa (H49). Os valores dados na hora ficam com quem lê a chave.
//! Nos builds de debug, ler uma chave que o schema não descreve para o processo, para o código
//! não ler uma setting sem documentação.
//!
//! As settings também dizem de onde vem a parte dos arquivos do Claude Code que o Trama lê
//! ([`ClaudeReader`]): a versão fixada de um arquivo, como a que a thread aceitou, ou a do disco.

mod live;
mod schema;
#[cfg(debug_assertions)]
mod shape;

use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use trama_extensions::{ClaudeFile, ClaudeFiles, ClaudeRead, Homes};

use crate::{providers, regular_file};

pub use live::{LiveSettings, Rejected};
pub use schema::{SCHEMA, Scope, SettingsSchema};

/// O nome do arquivo de settings, no diretório da instância e no `.trama` do workspace.
pub const FILE_NAME: &str = "settings.json";

/// As settings que valem num workspace: as camadas, da que vale menos para a que vale mais.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    layers: Vec<Layer>,
    claude: ClaudeReader,
}

/// Um arquivo de settings que uma thread lê: um do Trama, inteiro, ou a parte de um arquivo do
/// Claude Code que o Trama lê.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Trama(Scope),
    Claude(ClaudeFile),
}

/// De onde as settings leem a parte que o Trama lê dos arquivos do Claude Code.
#[derive(Debug, Clone, Default)]
pub struct ClaudeReader {
    /// As versões fixadas de alguns arquivos, como as que a rodada leu ou as que a thread aceitou;
    /// os outros arquivos são lidos do disco.
    pinned: Vec<(ClaudeFile, ClaudeRead)>,
}

impl ClaudeReader {
    /// Os arquivos, cada um na versão fixada ou na do disco.
    pub fn read(&self, files: Vec<ClaudeFile>) -> ClaudeFiles {
        let files = files
            .into_iter()
            .map(|file| {
                let pinned = self.pinned.iter().find(|(pinned, _)| *pinned == file);
                pinned.cloned().unwrap_or_else(|| {
                    let read = file.load(std::fs::read(file.file()));
                    (file, read)
                })
            })
            .collect();
        ClaudeFiles { files }
    }

    fn pin(&mut self, file: ClaudeFile, read: ClaudeRead) {
        self.pinned.retain(|(pinned, _)| *pinned != file);
        self.pinned.push((file, read));
    }
}

#[derive(Debug, Clone)]
struct Layer {
    /// O escopo do arquivo de onde a camada veio; `None` nos valores dados na hora.
    scope: Option<Scope>,
    /// O arquivo de onde a camada veio; `None` nos valores dados na hora.
    file: Option<PathBuf>,
    values: Map<String, Value>,
}

/// De onde vem o valor de uma chave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// O arquivo de settings deste escopo.
    File(Scope, PathBuf),
    /// Os valores dados na hora, como as flags do CLI.
    Given,
}

/// Por que as settings não puderam ser lidas.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// O arquivo existe, mas não pôde ser lido.
    #[error("não foi possível ler as settings em {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    /// O arquivo de settings não pôde ser gravado.
    #[error("{message}")]
    Write { message: String },
    /// O arquivo não é um objeto JSON.
    #[error("as settings em {} não são um objeto JSON: {message}", path.display())]
    Malformed { path: PathBuf, message: String },
    /// O valor da chave não tem o tipo que ela pede.
    #[error("a setting `{key}`{} não vale: {message}", place(file.as_deref()))]
    Invalid {
        key: String,
        /// O arquivo de onde o valor veio; `None` num valor dado na hora.
        file: Option<PathBuf>,
        message: String,
    },
    /// O schema das settings não vale, como um embutido no binário com uma palavra que o Trama
    /// não confere.
    #[error("o schema das settings não vale: {message}")]
    Schema { message: String },
}

impl SettingsError {
    /// Uma chave que existe com um valor que não serve.
    pub(crate) fn invalid(key: &str, file: Option<&Path>, message: impl Into<String>) -> Self {
        Self::Invalid {
            key: key.to_owned(),
            file: file.map(Path::to_path_buf),
            message: message.into(),
        }
    }
}

fn place(file: Option<&Path>) -> String {
    file.map(|file| format!(" em {}", file.display()))
        .unwrap_or_default()
}

impl Settings {
    /// As settings destes arquivos, do que vale menos para o que vale mais, cada um com o seu
    /// escopo. Um arquivo que não existe não tem nenhuma chave; o primeiro problema de um arquivo
    /// contra o schema o recusa.
    pub fn load<P: Into<PathBuf>>(
        files: impl IntoIterator<Item = (Scope, P)>,
    ) -> Result<Self, SettingsError> {
        let schema = SettingsSchema::trama()?;
        let layers = files
            .into_iter()
            .map(|(scope, file)| {
                let layer = read(scope, file.into())?;
                match checked(schema, &layer, scope).into_iter().next() {
                    Some(problem) => Err(problem),
                    None => Ok(layer),
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            layers,
            ..Self::default()
        })
    }

    /// Todos os problemas do arquivo, os do schema e os de um provider da M3a com chave de provider
    /// custom (H49); um arquivo que não existe não tem nenhum.
    /// Um arquivo que não é um objeto JSON é um problema; um que não pôde ser lido, um erro.
    pub fn check_file(path: &Path, scope: Scope) -> Result<Vec<SettingsError>, SettingsError> {
        let schema = SettingsSchema::trama()?;
        match read(scope, path.to_path_buf()) {
            Ok(layer) => Ok(checked(schema, &layer, scope)),
            Err(error @ SettingsError::Malformed { .. }) => Ok(vec![error]),
            Err(error) => Err(error),
        }
    }

    /// As settings destes arquivos já lidos, do que vale menos para o que vale mais, sem
    /// conferência.
    pub(crate) fn from_files(files: Vec<(Scope, PathBuf, Map<String, Value>)>) -> Self {
        let layers = files
            .into_iter()
            .map(|(scope, file, values)| Layer {
                scope: Some(scope),
                file: Some(file),
                values,
            })
            .collect();
        Self {
            layers,
            ..Self::default()
        }
    }

    /// Todas as settings, com as camadas mescladas e sem os `null`.
    pub(crate) fn merged(&self) -> Map<String, Value> {
        let merged = self
            .layers
            .iter()
            .fold(Value::Object(Map::new()), |below, layer| {
                merge(below, Value::Object(layer.values.clone()))
            });
        match without_nulls(merged) {
            Value::Object(values) => values,
            _ => Map::new(),
        }
    }

    /// De onde vem a camada mais forte cujos valores `defines` aceita.
    pub(crate) fn origin_of(
        &self,
        defines: impl Fn(&Map<String, Value>) -> bool,
    ) -> Option<Origin> {
        let layer = self
            .layers
            .iter()
            .rev()
            .find(|layer| defines(&layer.values))?;
        Some(match (layer.scope, &layer.file) {
            (Some(scope), Some(file)) => Origin::File(scope, file.clone()),
            _ => Origin::Given,
        })
    }

    /// As settings com as do arquivo `file` trocadas por `values`: a camada de um arquivo do
    /// Trama, ou a parte de um arquivo do Claude Code que o Trama lê.
    #[must_use]
    pub(crate) fn replacing(
        mut self,
        source: &Source,
        file: &Path,
        values: &Map<String, Value>,
    ) -> Self {
        match source {
            Source::Trama(_) => {
                for layer in &mut self.layers {
                    if layer.file.as_deref() == Some(file) {
                        values.clone_into(&mut layer.values);
                    }
                }
            }
            Source::Claude(claude) => self.claude.pin(claude.clone(), Ok(values.clone())),
        }
        self
    }

    /// As mesmas settings, com estas versões dos arquivos do Claude Code fixadas.
    #[must_use]
    pub(crate) fn pinning(mut self, files: ClaudeFiles) -> Self {
        for (file, read) in files.files {
            self.claude.pin(file, read);
        }
        self
    }

    /// Os arquivos de settings do Trama das camadas, com o escopo e as settings de cada um.
    pub(crate) fn files(&self) -> impl Iterator<Item = (Scope, &Path, &Map<String, Value>)> {
        self.layers
            .iter()
            .filter_map(|layer| Some((layer.scope?, layer.file.as_deref()?, &layer.values)))
    }

    /// De onde as settings leem os arquivos do Claude Code.
    pub(crate) const fn claude(&self) -> &ClaudeReader {
        &self.claude
    }

    /// Todos os arquivos do Claude Code do checkout, quando há um, e os do usuário, com as pastas
    /// pessoais, lidos pelas settings.
    pub(crate) fn claude_files(
        &self,
        homes: Option<&Homes>,
        checkout: Option<&Path>,
    ) -> ClaudeFiles {
        self.claude.read(ClaudeFile::all(homes, checkout))
    }

    /// As settings com `value` na chave, na frente dos arquivos, como uma flag do CLI.
    #[must_use]
    pub fn with(mut self, key: &str, value: Value) -> Self {
        #[cfg(debug_assertions)]
        assert_described::<Value>(&path(key));
        if self.layers.last().is_none_or(|layer| layer.file.is_some()) {
            self.layers.push(Layer {
                scope: None,
                file: None,
                values: Map::new(),
            });
        }
        if let Some(layer) = self.layers.last_mut() {
            insert(&mut layer.values, &path(key), value);
        }
        self
    }

    /// O valor da chave, lido como `T`, ou `None` quando nenhuma camada a define.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, SettingsError> {
        self.get_at(&path(key))
    }

    /// Lê nomes separados, preservando pontos que fazem parte de um id de provider.
    pub(crate) fn get_at<T: DeserializeOwned>(
        &self,
        path: &[&str],
    ) -> Result<Option<T>, SettingsError> {
        #[cfg(debug_assertions)]
        assert_described::<T>(path);
        let Some((value, file)) = self.value(path) else {
            return Ok(None);
        };
        serde_json::from_value(value)
            .map(Some)
            .map_err(|error| SettingsError::invalid(&path.join("."), file, error.to_string()))
    }

    /// O valor da chave em cada arquivo que a define, do que vale menos para o que vale mais, com
    /// o escopo e o caminho do arquivo, para as chaves que somam os arquivos em vez de mesclá-los,
    /// como os `hooks`. Os valores dados na hora ficam de fora.
    pub(crate) fn each_file(&self, key: &str) -> Vec<(Scope, &Path, &Value)> {
        #[cfg(debug_assertions)]
        assert_described::<Value>(&path(key));
        let path = path(key);
        self.layers
            .iter()
            .filter_map(
                |layer| match (layer.scope, &layer.file, lookup(&layer.values, &path)) {
                    (Some(scope), Some(file), Lookup::Found(value)) if !value.is_null() => {
                        Some((scope, file.as_path(), value))
                    }
                    _ => None,
                },
            )
            .collect()
    }

    /// O valor inteiro do caminho na camada mais forte que o define, sem mesclar com os das
    /// camadas de baixo, com o escopo e o arquivo dessa camada, para as entradas que valem
    /// inteiras, como as de `mcp.servers` (I27 do grill do M4b). `None` sem camada que o defina ou
    /// quando a mais forte o apaga com `null`; o escopo e o arquivo são `None` num valor dado na
    /// hora.
    pub(crate) fn strongest_at(
        &self,
        path: &[&str],
    ) -> Option<(&Value, Option<Scope>, Option<&Path>)> {
        #[cfg(debug_assertions)]
        assert_described::<Value>(path);
        for layer in self.layers.iter().rev() {
            match lookup(&layer.values, path) {
                Lookup::Found(value) if !value.is_null() => {
                    return Some((value, layer.scope, layer.file.as_deref()));
                }
                Lookup::Found(_) | Lookup::Replaced => return None,
                Lookup::Absent => {}
            }
        }
        None
    }

    /// O arquivo da camada mais forte que define o caminho; `None` num valor dado na hora ou
    /// sem camada que o defina.
    pub(crate) fn origin(&self, path: &[&str]) -> Option<&Path> {
        self.value(path).and_then(|(_, file)| file)
    }

    /// As chaves de primeiro nível dentro de `key` que têm valor, em ordem alfabética.
    pub fn keys(&self, key: &str) -> Vec<String> {
        #[cfg(debug_assertions)]
        assert_described::<Value>(&path(key));
        let mut keys: Vec<String> = match self.value(&path(key)) {
            Some((Value::Object(values), _)) => values
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, _)| name)
                .collect(),
            _ => Vec::new(),
        };
        keys.sort_unstable();
        keys
    }

    /// O valor no caminho com as camadas mescladas, e o arquivo da camada mais forte que o
    /// define. `null` conta como sem valor, também dentro de um objeto.
    fn value(&self, path: &[&str]) -> Option<(Value, Option<&Path>)> {
        let mut found: Option<(Value, Option<&Path>)> = None;
        for layer in &self.layers {
            match lookup(&layer.values, path) {
                Lookup::Found(value) => {
                    let merged = match found.take() {
                        Some((below, _)) => merge(below, value.clone()),
                        None => value.clone(),
                    };
                    found = Some((merged, layer.file.as_deref()));
                }
                Lookup::Replaced => found = None,
                Lookup::Absent => {}
            }
        }
        found
            .filter(|(value, _)| !value.is_null())
            .map(|(value, file)| (without_nulls(value), file))
    }
}

/// Os problemas da camada de um arquivo.
fn checked(schema: &SettingsSchema, layer: &Layer, scope: Scope) -> Vec<SettingsError> {
    layer.file.as_deref().map_or_else(Vec::new, |file| {
        problems(schema, &layer.values, scope, file)
    })
}

/// Os problemas de um arquivo de settings que não dependem dos outros: os do schema, num
/// provider da M3a as chaves que só valem num provider custom (H49), e o id de um agente conhecido
/// num provider ou num agente declarado (L175).
pub fn problems(
    schema: &SettingsSchema,
    values: &Map<String, Value>,
    scope: Scope,
    file: &Path,
) -> Vec<SettingsError> {
    let mut problems = schema.check(values, scope, file);
    problems.extend(providers::builtin_problems(values, file));
    problems.extend(crate::known_agents::conflicts(values, file));
    problems
}

/// Confere que o schema descreve a chave que o código lê e o que `T` lê abaixo dela: os campos de
/// uma struct e as variantes de um enum.
#[cfg(debug_assertions)]
fn assert_described<T: DeserializeOwned>(path: &[&str]) {
    let Ok(schema) = SettingsSchema::trama() else {
        return;
    };
    let key = path.join(".");
    assert!(
        schema.describes(path),
        "a chave `{key}` não está no settings.schema.json: descreva-a lá e em docs/settings.md"
    );
    let shape = shape::of::<T>();
    for field in shape.fields {
        assert!(
            schema.describes(&[path, &[field]].concat()),
            "a chave `{key}.{field}` não está no settings.schema.json: descreva-a lá e em \
             docs/settings.md"
        );
    }
    for variant in shape.variants {
        assert!(
            schema.accepts_text(path, variant),
            "o valor `{variant}` de `{key}` não está no settings.schema.json: descreva-o lá e em \
             docs/settings.md"
        );
    }
}

/// O valor sem os membros `null` dos objetos, que só apagam a chave das camadas de baixo.
fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, value)| (name, without_nulls(value)))
                .collect(),
        ),
        other => other,
    }
}

/// A camada de um arquivo: vazia quando ele não existe.
fn read(scope: Scope, path: PathBuf) -> Result<Layer, SettingsError> {
    let values = match regular_file::read(&path) {
        Ok(bytes) => parse(&path, &bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Map::new(),
        Err(source) => return Err(SettingsError::Read { path, source }),
    };
    Ok(Layer {
        scope: Some(scope),
        file: Some(path),
        values,
    })
}

/// As settings dos bytes lidos de um arquivo: um objeto JSON em UTF-8.
pub fn parse(path: &Path, bytes: &[u8]) -> Result<Map<String, Value>, SettingsError> {
    let text = std::str::from_utf8(bytes).map_err(|error| SettingsError::Read {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, error),
    })?;
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(values)) => Ok(values),
        Ok(_) => Err(SettingsError::Malformed {
            path: path.to_path_buf(),
            message: "o arquivo precisa ser um objeto".to_owned(),
        }),
        Err(error) => Err(SettingsError::Malformed {
            path: path.to_path_buf(),
            message: error.to_string(),
        }),
    }
}

fn path(key: &str) -> Vec<&str> {
    key.split('.').collect()
}

/// O que uma camada diz de um caminho.
enum Lookup<'a> {
    /// O valor no caminho.
    Found(&'a Value),
    /// Um valor que não é objeto no meio do caminho, como `null`, troca tudo o que as camadas de
    /// baixo têm ali.
    Replaced,
    /// A camada não fala do caminho.
    Absent,
}

fn lookup<'a>(values: &'a Map<String, Value>, path: &[&str]) -> Lookup<'a> {
    let Some((first, rest)) = path.split_first() else {
        return Lookup::Absent;
    };
    match (values.get(*first), rest.is_empty()) {
        (None, _) => Lookup::Absent,
        (Some(value), true) => Lookup::Found(value),
        (Some(Value::Object(values)), false) => lookup(values, rest),
        (Some(_), false) => Lookup::Replaced,
    }
}

fn insert(values: &mut Map<String, Value>, path: &[&str], value: Value) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        values.insert((*first).to_owned(), value);
        return;
    }
    let entry = values
        .entry((*first).to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(inner) = entry {
        insert(inner, rest, value);
    }
}

/// `above` sobre `below`: dois objetos se mesclam chave por chave; senão vale `above`.
fn merge(below: Value, above: Value) -> Value {
    match (below, above) {
        (Value::Object(mut below), Value::Object(above)) => {
            for (key, value) in above {
                let merged = match below.remove(&key) {
                    Some(old) => merge(old, value),
                    None => value,
                };
                below.insert(key, merged);
            }
            Value::Object(below)
        }
        (_, above) => above,
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
