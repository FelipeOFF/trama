//! O `installed_plugins.json` do Claude Code: um registro por instalação de cada plugin, com o
//! escopo, a pasta da versão instalada no `cache/` e a versão.
//!
//! Um plugin pode estar instalado em mais de um escopo. Uma instalação de projeto ou local só vale
//! no checkout do `projectPath` dela; entre as que valem, a local vence a de projeto, que vence a
//! do usuário. O formato antigo, com um registro só por plugin no lugar da lista, também vale.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::PluginProblem;
use crate::claude_code;

/// O registro das instalações, na pasta dos plugins.
pub const FILE: &str = "installed_plugins.json";

/// Uma instalação que vale no checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// O id do plugin, `nome@marketplace`.
    pub id: String,
    /// A pasta da versão instalada.
    pub root: PathBuf,
    pub version: Option<String>,
}

/// As instalações que valem no checkout, uma por plugin, em ordem de id, e o que estava errado no
/// registro. Sem registro, nenhuma.
pub fn read(plugins: &Path, checkout: Option<&Path>) -> (Vec<Install>, Vec<PluginProblem>) {
    let file = plugins.join(FILE);
    let registry = match claude_code::read(&file) {
        Ok(Some(registry)) => registry,
        Ok(None) => return (Vec::new(), Vec::new()),
        Err(message) => {
            let message = format!("{message}, e nenhum plugin carrega");
            return (Vec::new(), vec![PluginProblem::new(None, &file, message)]);
        }
    };
    let Some(entries) = registry.get("plugins").and_then(Value::as_object) else {
        let message = "falta o objeto `plugins`, e nenhum plugin carrega";
        return (Vec::new(), vec![PluginProblem::new(None, &file, message)]);
    };
    let checkout = checkout.map(real);
    let mut installs = Vec::new();
    let mut problems = Vec::new();
    for (id, records) in entries {
        let records: Vec<&Value> = match records {
            Value::Array(records) => records.iter().collect(),
            record => vec![record],
        };
        let chosen = records
            .into_iter()
            .filter_map(|record| rank(record, checkout.as_deref()).map(|rank| (rank, record)))
            .min_by_key(|(rank, _)| *rank);
        let Some((_, record)) = chosen else {
            continue;
        };
        match record.get("installPath").and_then(Value::as_str) {
            Some(root) => installs.push(Install {
                id: id.clone(),
                root: PathBuf::from(root),
                version: record
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }),
            None => problems.push(PluginProblem::new(
                Some(id),
                &file,
                "o registro da instalação não tem `installPath`, e o plugin fica de fora",
            )),
        }
    }
    installs.sort_by(|a, b| a.id.cmp(&b.id));
    (installs, problems)
}

/// A ordem de uma instalação que vale no checkout, da que vence para a que perde; `None` numa de
/// projeto ou local de outro checkout.
fn rank(record: &Value, checkout: Option<&Path>) -> Option<u8> {
    let scope = record.get("scope").and_then(Value::as_str);
    let here = || {
        let project = record.get("projectPath").and_then(Value::as_str)?;
        checkout.filter(|checkout| *checkout == real(Path::new(project)))
    };
    match scope {
        Some("local") => here().map(|_| 0),
        Some("project") => here().map(|_| 1),
        Some("user") | None => Some(2),
        Some(_) => Some(3),
    }
}

/// O caminho real, com os symlinks resolvidos; o próprio caminho quando ele não pode ser lido.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
