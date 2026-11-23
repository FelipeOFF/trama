//! As fontes de valores com nome da redação que vêm do disco (J16 c, e): os `.env*` e o
//! `mise.toml` do checkout e de cada repositório dele, e os arquivos de credencial da pasta home.
//!
//! Cada arquivo é relido só quando a data de modificação ou o tamanho mudam, no começo de cada
//! turno e de cada envio. Um arquivo apagado sai do conjunto; um que não se lê não derruba nada.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use crate::dotenv;

mod credential_files;
mod names;

pub use names::is_secret_name;

/// O nome do arquivo do mise de onde vem a tabela `[env]`.
const MISE: &str = "mise.toml";

/// Os valores lidos de cada arquivo, pelo caminho, e as pastas de checkout já vistas.
#[derive(Default)]
pub struct DiskSources {
    state: Mutex<State>,
}

impl fmt::Debug for DiskSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores são segredos: só a quantidade aparece.
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("DiskSources")
            .field("files", &state.files.len())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct State {
    /// As pastas cujos `.env*` e `mise.toml` entram: a raiz e os repositórios de cada checkout
    /// cujos turnos o processo rodou.
    dirs: BTreeSet<PathBuf>,
    files: BTreeMap<PathBuf, Read>,
}

/// O que um arquivo deu na última leitura e a versão dele naquela hora.
struct Read {
    version: Version,
    values: Vec<(String, String)>,
}

/// A data de modificação e o tamanho de um arquivo.
type Version = (SystemTime, u64);

/// Os valores com nome de um arquivo, cada um como `(nome, valor)`.
pub type Values = Vec<(String, String)>;

/// Os valores com nome do texto de um arquivo; um texto que não se lê não dá nada.
pub type Parse = fn(&Path, &str) -> Values;

impl DiskSources {
    /// Os valores com nome de segredo dos `.env*` e do `[env]` do `mise.toml` das pastas dadas e
    /// das que o processo já viu, de cada arquivo, cada um como `(nome, valor)`.
    ///
    /// Um processo que roda turnos em mais de um checkout redige com os valores de todos eles:
    /// um trecho a mais redigido, nunca um a menos.
    pub fn checkout(&self, dirs: &[PathBuf]) -> Vec<(PathBuf, Values)> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.dirs.extend(dirs.iter().cloned());
        let files: Vec<PathBuf> = state
            .dirs
            .iter()
            .flat_map(|dir| checkout_files(dir))
            .collect();
        let values = files
            .iter()
            .map(|file| {
                let values = state.values(file, parse_checkout_file).to_vec();
                (file.clone(), values)
            })
            .collect();
        let kept: BTreeSet<&PathBuf> = files.iter().collect();
        state
            .files
            .retain(|file, _| kept.contains(file) || !is_checkout_file(file));
        values
    }
}

impl DiskSources {
    /// Os campos de segredo dos arquivos de credencial da pasta home, de cada arquivo, cada um
    /// como `(campo, valor)`. Um arquivo ausente ou que não se lê não dá nada e não impede os
    /// outros.
    pub fn credentials(&self, home: &Path) -> Vec<(PathBuf, Values)> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        credential_files::FILES
            .iter()
            .map(|(file, parse)| {
                let file = home.join(file);
                let values = state.values(&file, *parse).to_vec();
                (file, values)
            })
            .collect()
    }
}

impl State {
    /// Os valores do arquivo: os da última leitura, se ele não mudou, ou os de uma leitura nova.
    /// Um arquivo que sumiu ou que não se lê não dá nada.
    fn values(&mut self, file: &Path, parse: Parse) -> &[(String, String)] {
        let Some(version) = version(file) else {
            self.files.remove(file);
            return &[];
        };
        let fresh = self
            .files
            .get(file)
            .is_some_and(|read| read.version == version);
        if !fresh {
            let values = fs::read_to_string(file)
                .map(|text| parse(file, &text))
                .unwrap_or_default();
            self.files
                .insert(file.to_path_buf(), Read { version, values });
        }
        self.files
            .get(file)
            .map_or(&[], |read| read.values.as_slice())
    }
}

fn version(file: &Path) -> Option<Version> {
    let metadata = fs::metadata(file).ok().filter(fs::Metadata::is_file)?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// Os `.env*` e o `mise.toml` da pasta, em ordem de nome.
fn checkout_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_checkout_file(path) && path.is_file())
        .collect();
    files.sort();
    files
}

/// Se o arquivo é um `.env`, um `.env.<qualquer coisa>` ou o `mise.toml`.
fn is_checkout_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == ".env" || name.starts_with(".env.") || name == MISE)
}

/// Se o arquivo do checkout é o do mise, de onde vem a tabela `[env]`, e não um `.env`.
pub fn is_mise(file: &Path) -> bool {
    file.file_name().is_some_and(|name| name == MISE)
}

/// Os valores com nome de segredo do arquivo do checkout. Um `mise.toml` que não se lê fica de
/// fora inteiro; de um `.env`, entram as linhas que se leem.
fn parse_checkout_file(file: &Path, text: &str) -> Vec<(String, String)> {
    let values = if is_mise(file) {
        mise_env(text).unwrap_or_default()
    } else {
        dotenv::readable(text)
    };
    values
        .into_iter()
        .filter(|(name, _)| is_secret_name(name))
        .collect()
}

/// Os textos da tabela `[env]` do `mise.toml`, pelo nome da variável.
fn mise_env(text: &str) -> Option<Vec<(String, String)>> {
    let table: toml::Table = text.parse().ok()?;
    let Some(toml::Value::Table(env)) = table.get("env") else {
        return Some(Vec::new());
    };
    Some(
        env.iter()
            .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect(),
    )
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
