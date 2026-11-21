//! Os componentes de um plugin (I14 do grill do M4b), como o Claude Code os acha.
//!
//! As skills vêm da pasta `skills/` e das pastas que a chave `skills` do manifesto acrescenta; um
//! plugin sem nenhuma delas e com `SKILL.md` na raiz é uma skill só. Os commands, o formato antigo
//! de skill, vêm dos `.md` da pasta `commands/`, ou, com a chave `commands` no manifesto, só dos
//! arquivos, das pastas e do mapa de nome para `source` ou `content` que ela declara. Os agents vêm
//! dos `.md` da pasta `agents/`, ou dos que a chave `agents` lista, e o Trama só os mostra. Os
//! servidores MCP vêm do `.mcp.json` e da chave `mcpServers`, que se somam.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use serde_json::Map;

use super::{Plugin, PluginProblem};
use crate::claude_code;
use crate::skills::SKILL_FILE;

/// A pasta de skills do padrão, relativa à raiz do plugin.
const SKILLS_DIR: &str = "skills";

/// A pasta de commands do padrão, relativa à raiz do plugin.
const COMMANDS_DIR: &str = "commands";

/// A pasta de agents do padrão, relativa à raiz do plugin.
const AGENTS_DIR: &str = "agents";

/// O arquivo de servidores MCP do padrão, relativo à raiz do plugin.
const MCP_FILE: &str = ".mcp.json";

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
            None | Some(Value::Null) => {
                commands.extend(markdown(&self.root.join(COMMANDS_DIR)).map(command));
            }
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
                        Ok(path) => commands.extend(markdown(&path).map(command)),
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

    /// Os nomes dos agents do plugin, que o Trama não carrega: os `.md` da pasta `agents/`, ou só
    /// os que a chave `agents` do manifesto lista.
    pub fn agents(&self) -> Vec<String> {
        let files: Vec<PathBuf> = match self.manifest.get("agents") {
            None | Some(Value::Null) => markdown(&self.root.join(AGENTS_DIR)).collect(),
            declared => entries(declared)
                .into_iter()
                .filter_map(Value::as_str)
                .filter_map(|path| self.component(path).ok())
                .flat_map(|path| markdown(&path).collect::<Vec<_>>())
                .collect(),
        };
        files.iter().filter_map(|file| stem(file)).collect()
    }

    /// Os servidores MCP do plugin pelo nome, com a declaração como veio: os do `.mcp.json`, com
    /// ou sem o envoltório `mcpServers`, e depois os da chave `mcpServers` do manifesto, um mapa
    /// ou o caminho de um `.json`, ou uma lista deles. Um nome declarado depois troca o de antes.
    /// Os pacotes MCP (`.mcpb`, `.dxt`) e as URLs ficam de fora.
    pub fn mcp_servers(&self) -> (Vec<(String, Value)>, Vec<PluginProblem>) {
        let mut servers = Vec::new();
        let mut problems = Vec::new();
        self.mcp_file(&self.root.join(MCP_FILE), &mut servers, &mut problems);
        for entry in entries(self.manifest.get("mcpServers")) {
            match entry {
                Value::Object(map) => merge(&mut servers, map),
                Value::String(path) if is_json(path) => match self.component(path) {
                    Ok(file) => self.mcp_file(&file, &mut servers, &mut problems),
                    Err(reason) => problems.push(self.manifest_problem(format!(
                        "o caminho `{path}` do `mcpServers` {reason}, e os servidores dele ficam \
                         de fora"
                    ))),
                },
                Value::String(_) => {}
                _ => problems.push(self.manifest_problem(
                    "o `mcpServers` precisa ser um mapa, um caminho ou uma lista deles, e fica de \
                     fora",
                )),
            }
        }
        (servers, problems)
    }

    /// Os servidores de um arquivo MCP do plugin; um arquivo que não existe não tem nenhum.
    fn mcp_file(
        &self,
        file: &Path,
        servers: &mut Vec<(String, Value)>,
        problems: &mut Vec<PluginProblem>,
    ) {
        match claude_code::read(file) {
            Ok(Some(values)) => match values.get("mcpServers") {
                Some(Value::Object(map)) => merge(servers, map),
                _ => merge(servers, &values),
            },
            Ok(None) => {}
            Err(message) => problems.push(PluginProblem::new(
                Some(&self.id),
                file,
                format!("{message}, e os servidores MCP do arquivo ficam de fora"),
            )),
        }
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

/// O `.md`, ou os `.md` de uma pasta, sem descer nas pastas dentro dela, em ordem de nome. Uma
/// pasta que não existe não tem nenhum.
fn markdown(path: &Path) -> impl Iterator<Item = PathBuf> {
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
}

/// O command de um `.md`, com o nome do arquivo.
fn command(file: PathBuf) -> PluginCommand {
    PluginCommand {
        name: stem(&file).unwrap_or_default(),
        file,
        content: None,
        description: None,
        argument_hint: None,
    }
}

/// Se o caminho é de um arquivo `.json`, e não de um pacote MCP ou de uma URL.
fn is_json(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

/// O nome do arquivo sem a extensão.
fn stem(file: &Path) -> Option<String> {
    Some(file.file_stem()?.to_string_lossy().into_owned())
}

/// Soma os servidores do mapa, com um nome repetido trocando a declaração de antes.
fn merge(servers: &mut Vec<(String, Value)>, map: &Map<String, Value>) {
    for (name, server) in map {
        match servers.iter_mut().find(|(known, _)| known == name) {
            Some((_, known)) => known.clone_from(server),
            None => servers.push((name.clone(), server.clone())),
        }
    }
}
