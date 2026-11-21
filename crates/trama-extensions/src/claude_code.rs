//! Os arquivos de settings do Claude Code de onde vêm hooks (I05 do grill do M4b): o
//! `~/.claude/settings.json` da pessoa e o `.claude/settings.json` e o
//! `.claude/settings.local.json` do checkout.
//!
//! Desses arquivos o Trama só lê o `hooks` e o `disableAllHooks`. O resto deles é do Claude Code e
//! não passa pelo schema das settings do Trama.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::{Homes, HookCatalog, HookOrigin, HookProblem};

/// A chave dos hooks, no Claude Code e no Trama.
pub const HOOKS: &str = "hooks";

/// A chave que desliga todos os hooks, no Claude Code e no Trama.
pub const DISABLE_ALL_HOOKS: &str = "disableAllHooks";

/// Os arquivos de settings do Claude Code de um checkout que existem e valem, do que vale mais
/// para o que vale menos, como no Claude Code: o local, o do projeto e o do usuário.
#[derive(Debug, Clone, Default)]
pub struct ClaudeSettings {
    files: Vec<(HookOrigin, Map<String, Value>)>,
    problems: Vec<ClaudeProblem>,
}

/// Uma parte de um arquivo do Claude Code que o Trama deixou de fora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeProblem {
    /// O arquivo não pôde ser lido ou não é um objeto JSON.
    File { file: PathBuf, message: String },
    /// O `disableAllHooks` do arquivo não é `true` nem `false`.
    DisableAllHooks { file: PathBuf },
}

impl fmt::Display for ClaudeProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { file, message } => write!(
                formatter,
                "o arquivo do Claude Code {} não vale e fica de fora: {message}",
                file.display()
            ),
            Self::DisableAllHooks { file } => write!(
                formatter,
                "o `{DISABLE_ALL_HOOKS}` em {} não vale e fica de fora: precisa ser true ou false",
                file.display()
            ),
        }
    }
}

impl ClaudeSettings {
    /// Os arquivos do Claude Code do checkout em `checkout`, quando há um, e, com as pastas
    /// pessoais, o do usuário. Um arquivo que não existe não tem nada; um que não pôde ser lido ou
    /// não é um objeto JSON fica de fora, com um problema.
    pub fn read(homes: Option<&Homes>, checkout: Option<&Path>) -> Self {
        let project = checkout.map(|checkout| checkout.join(".claude"));
        let origins = [
            project
                .as_ref()
                .map(|project| HookOrigin::ClaudeLocal(project.join("settings.local.json"))),
            project
                .as_ref()
                .map(|project| HookOrigin::ClaudeProject(project.join("settings.json"))),
            homes.map(|homes| HookOrigin::ClaudeUser(homes.claude_settings())),
        ];
        let mut settings = Self::default();
        for origin in origins.into_iter().flatten() {
            let file = origin.file().clone();
            match read(&file) {
                Ok(Some(mut values)) => {
                    if values
                        .get(DISABLE_ALL_HOOKS)
                        .is_some_and(|value| !value.is_boolean() && !value.is_null())
                    {
                        values.remove(DISABLE_ALL_HOOKS);
                        settings
                            .problems
                            .push(ClaudeProblem::DisableAllHooks { file });
                    }
                    settings.files.push((origin, values));
                }
                Ok(None) => {}
                Err(message) => settings
                    .problems
                    .push(ClaudeProblem::File { file, message }),
            }
        }
        settings
    }

    /// O `disableAllHooks` do arquivo que vale mais entre os que o definem, com o arquivo.
    pub fn disable_all_hooks(&self) -> Option<(bool, &Path)> {
        self.files.iter().find_map(|(origin, values)| {
            values
                .get(DISABLE_ALL_HOOKS)
                .and_then(Value::as_bool)
                .map(|disabled| (disabled, origin.file().as_path()))
        })
    }

    /// Soma ao catálogo os hooks de cada arquivo, do que vale mais para o que vale menos, e
    /// devolve os problemas do que ficou de fora.
    pub fn add_hooks(&self, catalog: &mut HookCatalog) -> Vec<HookProblem> {
        self.files
            .iter()
            .filter_map(|(origin, values)| {
                values
                    .get(HOOKS)
                    .filter(|hooks| !hooks.is_null())
                    .map(|hooks| catalog.add(origin, hooks))
            })
            .flatten()
            .collect()
    }

    /// O que ficou de fora dos arquivos.
    pub fn problems(&self) -> &[ClaudeProblem] {
        &self.problems
    }
}

/// O objeto JSON de um arquivo, `None` quando ele não existe, ou por que ele não vale.
fn read(file: &Path) -> Result<Option<Map<String, Value>>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("não foi possível ler: {error}")),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(values)) => Ok(Some(values)),
        Ok(_) => Err("o arquivo precisa ser um objeto JSON".to_owned()),
        Err(error) => Err(format!("não é um JSON válido: {error}")),
    }
}
