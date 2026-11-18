//! As chaves que o CLI do `OpenCode` guarda no `auth.json` dele.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Uma entrada do `auth.json`. Só as de chave (`"type": "api"`) têm `key`; os logins do CLI não
/// servem ao Trama.
#[derive(Deserialize)]
struct Entry {
    key: Option<String>,
}

/// A chave de `id` no primeiro arquivo que a tiver, com o arquivo de onde veio.
///
/// Arquivo ausente, ilegível ou sem a chave é pulado, como na referência.
pub(super) fn key(files: &[PathBuf], id: &str) -> Option<(String, PathBuf)> {
    files
        .iter()
        .find_map(|file| read(file, id).map(|key| (key, file.clone())))
}

fn read(file: &Path, id: &str) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let mut entries: HashMap<String, Entry> = serde_json::from_str(&text).ok()?;
    let key = entries.remove(id)?.key?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// Onde o CLI do `OpenCode` guarda o `auth.json`, como a referência procura, a partir do home.
pub(super) fn default_files(home: &Path) -> Vec<PathBuf> {
    let mut files = vec![
        home.join(".local/share/opencode/auth.json"),
        home.join(".config/opencode/auth.json"),
    ];
    let config = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    let platform = config.join("opencode/auth.json");
    if !files.contains(&platform) {
        files.push(platform);
    }
    files
}
