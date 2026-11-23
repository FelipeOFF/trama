//! As regras da redação que vêm das settings (J16, J18, J39): os padrões da pessoa em
//! `redaction.patterns`, o `redaction.allow` e o liga e desliga das fontes em
//! `redaction.sources.*`.
//!
//! O `redaction.allow` e o `redaction.sources.*` só valem na instância: o schema recusa o arquivo
//! do workspace que os traz. O `redaction.patterns` vale nos dois arquivos, e a leitura soma as
//! camadas em vez de mesclá-las: os padrões do workspace se acrescentam aos da instância, e um `[]`
//! ou um `null` no workspace não apaga os da instância.
//!
//! O conjunto de redação é um só no processo, e o banco o aplica a toda gravação. Num processo
//! que roda turnos de mais de um workspace, os padrões do workspace de cada um ficam guardados e
//! valem para todos: um trecho a mais redigido, nunca um a menos.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;
use serde_json::Value;
use trama_core::redaction::{Allowed, Pattern, Rules, Source};
use trama_remote_protocol::{PatternConfig, RedactionConfig, RedactionSources};

pub use trama_tools::sources::DiskSources;
use trama_tools::sources::is_secret_name;

use crate::{Settings, SettingsError, SettingsScope};

/// Os padrões da pessoa (`redaction.patterns`).
pub const PATTERNS_SETTING: &str = "redaction.patterns";
/// Os nomes e os tipos que deixam de ser redigidos (`redaction.allow`).
pub const ALLOW_SETTING: &str = "redaction.allow";
/// O liga e desliga dos padrões embutidos (`redaction.sources.patterns`).
pub const BUILTIN_PATTERNS_SETTING: &str = "redaction.sources.patterns";

/// O liga e desliga de cada fonte de valores com nome, pela chave.
const SOURCE_SETTINGS: [(&str, Source); 4] = [
    ("redaction.sources.vault", Source::Vault),
    ("redaction.sources.checkout_files", Source::Checkout),
    ("redaction.sources.process_env", Source::Process),
    (
        "redaction.sources.credential_files",
        Source::CredentialFiles,
    ),
];

/// As variáveis com nome de segredo, das que o seam de ambiente enumera (J16 d).
pub fn secret_vars(vars: Vec<(String, String)>) -> Vec<(String, String)> {
    vars.into_iter()
        .filter(|(name, _)| is_secret_name(name))
        .collect()
}

/// Um padrão de `redaction.patterns`, como está no arquivo.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PatternSetting {
    #[serde(rename = "type")]
    kind: String,
    regex: String,
}

/// Os padrões do workspace de cada raiz cujos turnos o processo rodou.
#[derive(Debug, Default)]
pub struct WorkspacePatterns {
    by_root: Mutex<BTreeMap<PathBuf, Vec<Pattern>>>,
}

impl WorkspacePatterns {
    /// As regras das settings, com os padrões do workspace desta raiz no lugar dos que ela tinha e
    /// os das outras raízes que o processo já viu.
    pub fn rules(&self, settings: &Settings, root: Option<&Path>) -> Result<Rules, SettingsError> {
        let allowed = settings
            .get::<Vec<String>>(ALLOW_SETTING)?
            .unwrap_or_default()
            .iter()
            .map(|entry| {
                entry
                    .parse::<Allowed>()
                    .map_err(|error| SettingsError::invalid(ALLOW_SETTING, None, error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let builtin = settings
            .get::<bool>(BUILTIN_PATTERNS_SETTING)?
            .unwrap_or(true);
        let mut off = Vec::new();
        for (key, source) in SOURCE_SETTINGS {
            if !settings.get::<bool>(key)?.unwrap_or(true) {
                off.push(source);
            }
        }
        let mut instance = Vec::new();
        let mut workspace = Vec::new();
        for (scope, file, value) in settings.each_file(PATTERNS_SETTING) {
            let patterns = patterns(file, value)?;
            match scope {
                SettingsScope::Instance => instance.extend(patterns),
                SettingsScope::Workspace => workspace.extend(patterns),
            }
        }
        let mut by_root = self.by_root.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(root) = root {
            by_root.insert(root.to_path_buf(), workspace);
        }
        let workspaces: Vec<Pattern> = by_root.values().flatten().cloned().collect();
        drop(by_root);
        Ok(Rules::new()
            .with_builtin(builtin)
            .with_patterns(instance)
            .with_patterns(workspaces)
            .allowing(allowed)
            .without_sources(off))
    }
}

/// A redação que o Trama manda ao cliente remoto no `initialize` (J28): o liga e desliga das
/// fontes que ele lê do lado de lá, os padrões das duas camadas somados e o `redaction.allow`. Os
/// nomes do cofre ficam com quem chama; nenhum valor vai.
pub fn remote(settings: &Settings) -> Result<RedactionConfig, SettingsError> {
    let on = |key: &str| -> Result<bool, SettingsError> {
        Ok(settings.get::<bool>(key)?.unwrap_or(true))
    };
    let mut patterns = Vec::new();
    for (_, file, value) in settings.each_file(PATTERNS_SETTING) {
        let invalid =
            |message: String| SettingsError::invalid(PATTERNS_SETTING, Some(file), message);
        let read: Vec<PatternSetting> =
            serde_json::from_value(value.clone()).map_err(|error| invalid(error.to_string()))?;
        patterns.extend(read.into_iter().map(|pattern| PatternConfig {
            kind: pattern.kind,
            regex: pattern.regex,
        }));
    }
    Ok(RedactionConfig {
        sources: RedactionSources {
            checkout_files: on("redaction.sources.checkout_files")?,
            process_env: on("redaction.sources.process_env")?,
            credential_files: on("redaction.sources.credential_files")?,
            patterns: on(BUILTIN_PATTERNS_SETTING)?,
        },
        patterns,
        allow: settings
            .get::<Vec<String>>(ALLOW_SETTING)?
            .unwrap_or_default(),
        vault_names: Vec::new(),
    })
}

/// Os padrões de um arquivo de settings.
fn patterns(file: &Path, value: &Value) -> Result<Vec<Pattern>, SettingsError> {
    let invalid = |message: String| SettingsError::invalid(PATTERNS_SETTING, Some(file), message);
    let settings: Vec<PatternSetting> =
        serde_json::from_value(value.clone()).map_err(|error| invalid(error.to_string()))?;
    settings
        .into_iter()
        .map(|setting| {
            Pattern::new(&setting.kind, &setting.regex).map_err(|error| invalid(error.to_string()))
        })
        .collect()
}
