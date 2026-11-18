//! As settings da instância e do workspace (H31).
//!
//! O `settings.json` do diretório da instância vale para todas as threads, e o
//! `.trama/settings.json` da raiz do workspace sobrescreve chave por chave: um objeto se mescla
//! com o de baixo, e qualquer outro valor o substitui, inclusive `null`, que apaga a chave. Os
//! valores dados na hora, como as flags do CLI, passam na frente dos dois arquivos.
//!
//! Uma chave é o caminho até o valor, com os nomes separados por ponto, como `sandbox.enabled`.

use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::regular_file;

/// O nome do arquivo de settings, no diretório da instância e no `.trama` do workspace.
pub const FILE_NAME: &str = "settings.json";

/// As settings que valem num workspace: as camadas, da que vale menos para a que vale mais.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    layers: Vec<Layer>,
}

#[derive(Debug, Clone)]
struct Layer {
    /// O arquivo de onde a camada veio; `None` nos valores dados na hora.
    file: Option<PathBuf>,
    values: Map<String, Value>,
}

/// Por que as settings não puderam ser lidas.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// O arquivo existe, mas não pôde ser lido.
    #[error("não foi possível ler as settings em {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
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
    /// As settings destes arquivos, do que vale menos para o que vale mais. Um arquivo que não
    /// existe não tem nenhuma chave.
    pub fn load<P: Into<PathBuf>>(
        files: impl IntoIterator<Item = P>,
    ) -> Result<Self, SettingsError> {
        let layers = files
            .into_iter()
            .map(|file| read(file.into()))
            .collect::<Result<_, _>>()?;
        Ok(Self { layers })
    }

    /// As settings com `value` na chave, na frente dos arquivos, como uma flag do CLI.
    #[must_use]
    pub fn with(mut self, key: &str, value: Value) -> Self {
        if self.layers.last().is_none_or(|layer| layer.file.is_some()) {
            self.layers.push(Layer {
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
        let Some((value, file)) = self.value(path) else {
            return Ok(None);
        };
        serde_json::from_value(value)
            .map(Some)
            .map_err(|error| SettingsError::invalid(&path.join("."), file, error.to_string()))
    }

    /// As chaves de primeiro nível dentro de `key` que têm valor, em ordem alfabética.
    pub fn keys(&self, key: &str) -> Vec<String> {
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
    /// define. `null` conta como sem valor.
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
        found.filter(|(value, _)| !value.is_null())
    }
}

/// A camada de um arquivo: vazia quando ele não existe.
fn read(path: PathBuf) -> Result<Layer, SettingsError> {
    let text = match regular_file::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Layer {
                file: Some(path),
                values: Map::new(),
            });
        }
        Err(source) => return Err(SettingsError::Read { path, source }),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(values)) => Ok(Layer {
            file: Some(path),
            values,
        }),
        Ok(_) => Err(SettingsError::Malformed {
            path,
            message: "o arquivo precisa ser um objeto".to_owned(),
        }),
        Err(error) => Err(SettingsError::Malformed {
            path,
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
