//! As skills e os commands de um plugin (I14 do grill do M4b), como o Claude Code os acha.
//!
//! As skills vêm da pasta `skills/` e das pastas que a chave `skills` do manifesto acrescenta; um
//! plugin sem nenhuma delas e com `SKILL.md` na raiz é uma skill só. Os commands, o formato antigo
//! de skill, vêm dos `.md` da pasta `commands/`, ou, com a chave `commands` no manifesto, só dos
//! arquivos, das pastas e do mapa de nome para `source` ou `content` que ela declara.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Plugin, PluginProblem};
use crate::skills::SKILL_FILE;

/// A pasta de skills do padrão, relativa à raiz do plugin.
const SKILLS_DIR: &str = "skills";

/// A pasta de commands do padrão, relativa à raiz do plugin.
const COMMANDS_DIR: &str = "commands";

/// Um command de um plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginCommand {
    /// O nome, sem o do plugin: o do mapa do manifesto, ou o do arquivo sem o `.md`.
    pub name: String,
    /// O `.md` do command, ou o manifesto quando o corpo está nele.
    pub file: PathBuf,
    /// O corpo que o manifesto dá em `content`, no lugar do arquivo.
    pub content: Option<String>,
    /// A descrição que o manifesto dá, que vence a do arquivo.
    pub description: Option<String>,
    /// A dica de argumentos que o manifesto dá, que vence a do arquivo.
    pub argument_hint: Option<String>,
}

impl Plugin {
    /// As pastas onde as skills do plugin são procuradas, e o que ficou de fora da chave `skills`.
    pub fn skill_directories(&self) -> (Vec<PathBuf>, Vec<PluginProblem>) {
        let mut directories = Vec::new();
        let mut problems = Vec::new();
        let default = self.root.join(SKILLS_DIR);
        if default.is_dir() {
            directories.push(default);
        }
        let declared = self.manifest.get("skills");
        for entry in entries(declared) {
            match entry.as_str() {
                Some("." | "./") => directories.push(self.root.clone()),
                Some(path) => match self.component(path) {
                    Ok(dir) => directories.push(dir),
                    Err(reason) => problems.push(self.manifest_problem(format!(
                        "o caminho `{path}` do `skills` {reason}, e as skills dele ficam de fora"
                    ))),
                },
                None => problems.push(self.manifest_problem(
                    "o `skills` precisa ser um caminho ou uma lista deles, e fica de fora",
                )),
            }
        }
        let alone = declared.is_none_or(Value::is_null) && directories.is_empty();
        if alone && self.root.join(SKILL_FILE).is_file() {
            directories.push(self.root.clone());
        }
        (directories, problems)
    }

    /// Os commands do plugin, em ordem de nome dentro de cada fonte, e o que ficou de fora.
    pub fn commands(&self) -> (Vec<PluginCommand>, Vec<PluginProblem>) {
        let mut commands = Vec::new();
        let mut problems = Vec::new();
        match self.manifest.get("commands") {
            None | Some(Value::Null) => commands.extend(markdown(&self.root.join(COMMANDS_DIR))),
            Some(Value::Object(map)) => {
                for (name, entry) in map {
                    match self.declared_command(name, entry) {
                        Ok(command) => commands.push(command),
                        Err(problem) => problems.push(problem),
                    }
                }
            }
            Some(declared) => {
                for entry in entries(Some(declared)) {
                    let path = entry.as_str().unwrap_or_default();
                    match self.component(path) {
                        Ok(path) => commands.extend(markdown(&path)),
                        Err(reason) => problems.push(self.manifest_problem(format!(
                            "o caminho `{path}` do `commands` {reason}, e os commands dele ficam \
                             de fora"
                        ))),
                    }
                }
            }
        }
        (commands, problems)
    }

    /// Um command do mapa `commands` do manifesto, com o `source` ou o `content`.
    fn declared_command(&self, name: &str, entry: &Value) -> Result<PluginCommand, PluginProblem> {
        let text = |field: &str| entry.get(field).and_then(Value::as_str).map(str::to_owned);
        let left_out = |reason: &str| {
            self.manifest_problem(format!(
                "o command `{name}` do `commands` {reason}, e fica de fora"
            ))
        };
        let (file, content) = match (text("source"), text("content")) {
            (Some(source), None) => {
                let file = self.component(&source).map_err(|reason| {
                    left_out(&format!("tem o `source` `{source}`, que {reason}"))
                })?;
                (file, None)
            }
            (None, Some(content)) => (self.manifest_file(), Some(content)),
            _ => {
                return Err(left_out(
                    "precisa de um `source` ou de um `content`, só um deles",
                ));
            }
        };
        Ok(PluginCommand {
            name: name.to_owned(),
            file,
            content,
            description: text("description"),
            argument_hint: text("argumentHint"),
        })
    }

    fn manifest_problem(&self, message: impl Into<String>) -> PluginProblem {
        PluginProblem::new(Some(&self.id), &self.manifest_file(), message)
    }
}

/// As entradas de uma chave que aceita um valor ou uma lista deles.
fn entries(value: Option<&Value>) -> Vec<&Value> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(item) => vec![item],
    }
}

/// Os commands de um `.md`, ou dos `.md` de uma pasta, sem descer nas pastas dentro dela, em ordem
/// de nome. Uma pasta que não existe não tem nenhum.
fn markdown(path: &Path) -> Vec<PluginCommand> {
    let files: Vec<PathBuf> = if path.is_dir() {
        let mut files: Vec<PathBuf> = fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|file| file.is_file())
            .collect();
        files.sort_unstable();
        files
    } else {
        vec![path.to_path_buf()]
    };
    files
        .into_iter()
        .filter(|file| file.extension().is_some_and(|extension| extension == "md"))
        .filter_map(|file| {
            let name = file.file_stem()?.to_string_lossy().into_owned();
            Some(PluginCommand {
                name,
                file,
                content: None,
                description: None,
                argument_hint: None,
            })
        })
        .collect()
}
