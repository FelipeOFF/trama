//! As settings que um administrador impõe ao Claude Code da máquina (I60).
//!
//! O Trama só as confere de fora: elas decidem se o Claude Code aceita a trava que o Trama passa
//! pelo `managedSettings` do SDK e se ele aceita servidores MCP de quem o embute.
//!
//! Com uma fonte de administrador (o arquivo de managed settings, as pastas `managed-settings.d`,
//! o plist do MDM ou o cache do server-managed em `~/.claude/remote-settings.json`), o Claude Code
//! descarta as settings de quem o embute, salvo quando o administrador põe
//! `parentSettingsBehavior: "merge"`. Com um `managed-mcp.json`, ele sai quando recebe um servidor
//! que não seja do próprio SDK. Os caminhos são os do macOS e do Linux, a partir de uma raiz que os
//! testes trocam.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Homes;

/// A pasta do Claude Code de administrador no macOS, relativa à raiz do sistema.
const MAC_DIR: &str = "Library/Application Support/ClaudeCode";

/// A pasta do MDM no macOS, relativa à raiz do sistema.
const MAC_PREFERENCES: &str = "Library/Managed Preferences";

/// A pasta do Claude Code de administrador no Linux, relativa à raiz do sistema.
const LINUX_DIR: &str = "etc/claude-code";

const SETTINGS_FILE: &str = "managed-settings.json";
const SETTINGS_DIR: &str = "managed-settings.d";
const MCP_FILE: &str = "managed-mcp.json";
const PLIST: &str = "com.anthropic.claudecode.plist";
const REMOTE_SETTINGS: &str = "remote-settings.json";

/// A chave com que o administrador deixa as settings de quem embute o Claude Code valerem.
const PARENT_BEHAVIOR: &str = "parentSettingsBehavior";

/// O que o administrador da máquina impõe ao Claude Code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Managed {
    /// Os arquivos de administrador que fazem o Claude Code descartar as settings de quem o
    /// embute, como a trava do Trama; vazio quando ela vale.
    pub drops_parent: Vec<PathBuf>,
    /// O `managed-mcp.json` com que o Claude Code recusa servidores de quem o embute.
    pub mcp_config: Option<PathBuf>,
}

impl Managed {
    /// O que vale no Claude Code com a raiz do sistema em `system` e o HOME em `homes`.
    pub fn read(system: &Path, homes: Option<&Homes>) -> Self {
        let mut sources = Vec::new();
        for dir in [MAC_DIR, LINUX_DIR].map(|dir| system.join(dir)) {
            sources.push(dir.join(SETTINGS_FILE));
            sources.extend(json_files(&dir.join(SETTINGS_DIR)));
        }
        let preferences = system.join(MAC_PREFERENCES);
        sources.push(preferences.join(PLIST));
        sources.extend(
            subdirectories(&preferences)
                .into_iter()
                .map(|dir| dir.join(PLIST)),
        );
        if let Some(homes) = homes {
            sources.push(homes.claude_dir().join(REMOTE_SETTINGS));
        }
        let present: Vec<(PathBuf, bool)> = sources
            .into_iter()
            .filter_map(|file| tier(&file).map(|merges| (file, merges)))
            .collect();
        let merges = present.iter().any(|(_, merges)| *merges);
        Self {
            drops_parent: if merges {
                Vec::new()
            } else {
                present.into_iter().map(|(file, _)| file).collect()
            },
            mcp_config: [MAC_DIR, LINUX_DIR]
                .map(|dir| system.join(dir).join(MCP_FILE))
                .into_iter()
                .find(|file| file.is_file()),
        }
    }
}

/// Se o arquivo é uma fonte de administrador e se ela deixa as settings de quem embute o Claude
/// Code valerem; `None` quando ele não existe, não se lê ou não define nada.
fn tier(file: &Path) -> Option<bool> {
    let bytes = fs::read(file).ok()?;
    if file
        .extension()
        .is_some_and(|extension| extension == "plist")
    {
        // O plist do MDM pode ser binário; os nomes e os textos curtos ficam legíveis nele.
        return Some(contains(&bytes, PARENT_BEHAVIOR) && contains(&bytes, "merge"));
    }
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Object(settings) if !settings.is_empty() => {
            Some(settings.get(PARENT_BEHAVIOR).and_then(Value::as_str) == Some("merge"))
        }
        _ => None,
    }
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|window| window == text.as_bytes())
}

/// Os `.json` da pasta, em ordem de nome.
fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = entries(dir)
        .into_iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = entries(dir)
        .into_iter()
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect()
}
