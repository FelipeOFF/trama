//! The language extensions of the file tabs (#225): Zed's extensions that bring a language, which
//! the app downloads the first time a tab opens a file of a language it does not know, as the
//! reference's `extension_languages` does.
//!
//! The runtime downloads the extension from the extensions API that
//! `file_pane.language_extensions_url` names (Zed's, by default, as the reference's), keeps only
//! its languages (config and tree-sitter queries) and its grammars (WebAssembly) in
//! `extension-languages/<id>` in the instance directory, and answers from there afterwards
//! without downloading again. The extension's own code (`extension.wasm`) never reaches the disk:
//! the Trama does not run it.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::Runtime;
use crate::settings::{Scope, Settings, SettingsError};

/// The setting with the base URL of the extensions API.
pub const URL_SETTING: &str = "file_pane.language_extensions_url";

/// The extensions API of the reference, Zed's.
pub const DEFAULT_URL: &str = "https://api.zed.dev";

/// The folder in the instance directory where the extensions stay.
const DIR: &str = "extension-languages";

/// The versions of the extension format the Trama reads, as Zed asks the API for them.
const QUERY: [(&str, &str); 4] = [
    ("min_schema_version", "0"),
    ("max_schema_version", "1"),
    ("min_wasm_api_version", "0.0.1"),
    ("max_wasm_api_version", "999.0.0"),
];

/// Protections against a broken or hostile archive, fixed as the image decoding limits (L156).
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
const MAX_ID_LEN: usize = 64;

/// How long a download can take before it gives up.
const TIMEOUT: Duration = Duration::from_secs(120);

/// An extension kept in the instance: its languages and grammars, ready for a language registry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LanguageExtension {
    pub id: String,
    /// The folder of each language, with its `config.toml` and its queries, in name order.
    pub languages: Vec<PathBuf>,
    /// Each grammar's name and WebAssembly file, in name order.
    pub grammars: Vec<(String, PathBuf)>,
}

/// Why an extension could not be installed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LanguageExtensionError {
    #[error("invalid extension ID {0:?}")]
    InvalidId(String),
    #[error("the extensions API URL is invalid: {0}")]
    InvalidUrl(String),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error("the extensions API could not be reached: {0}")]
    Request(#[source] reqwest::Error),
    #[error("the extensions API answered with status {0}")]
    Status(u16),
    #[error("the extension archive exceeds the safety limits")]
    TooLarge,
    #[error("the extension archive is invalid or contains unsafe paths: {0}")]
    UnsafeArchive(String),
    #[error("the extension manifest names another extension, {0:?}")]
    ForeignManifest(String),
    #[error("the extension archive has no extension.toml or extension.json")]
    NoManifest,
    #[error("the extension could not be saved: {0}")]
    Io(#[from] io::Error),
}

impl Runtime {
    /// The extension `id`, from the instance when it was downloaded before, or else from the
    /// extensions API, kept in the instance for the next time. A failed download keeps nothing, so
    /// a later call tries again.
    pub async fn language_extension(
        &self,
        id: &str,
    ) -> Result<LanguageExtension, LanguageExtensionError> {
        if !valid_id(id) {
            return Err(LanguageExtensionError::InvalidId(id.to_owned()));
        }
        let root = self.instance().dir().join(DIR);
        let dir = root.join(id);
        if !dir.is_dir() {
            let settings = Settings::load([(Scope::Instance, self.instance().settings())])?;
            let base = settings
                .get::<String>(URL_SETTING)?
                .unwrap_or_else(|| DEFAULT_URL.to_owned());
            let archive = download(&base, id).await?;
            let id = id.to_owned();
            let target = dir.clone();
            tokio::task::spawn_blocking(move || install(&archive, &id, &root, &target))
                .await
                .map_err(|error| io::Error::other(error.to_string()))??;
        }
        scan(id, &dir)
    }
}

/// An ID the API could have: lowercase letters, digits, `-` and `_`.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
}

/// The gzipped tar of the extension's latest version the Trama can read.
async fn download(base: &str, id: &str) -> Result<Vec<u8>, LanguageExtensionError> {
    let endpoint = format!("{}/extensions/{id}/download", base.trim_end_matches('/'));
    let url = url::Url::parse_with_params(&endpoint, QUERY)
        .map_err(|error| LanguageExtensionError::InvalidUrl(error.to_string()))?;
    tracing::info!(%id, %url, "downloading recommended extension");
    let client = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .map_err(request_error)?;
    let mut response = client.get(url).send().await.map_err(request_error)?;
    if !response.status().is_success() {
        return Err(LanguageExtensionError::Status(response.status().as_u16()));
    }
    let mut archive = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if archive.len() + chunk.len() > MAX_ARCHIVE_BYTES {
            return Err(LanguageExtensionError::TooLarge);
        }
        archive.extend_from_slice(&chunk);
    }
    Ok(archive)
}

/// Unpacks what the Trama reads from the archive into a temporary folder of `root`, checks the
/// manifest, and moves the folder to `target` in one step, so a half-written extension is never
/// taken for a kept one.
fn install(
    archive: &[u8],
    id: &str,
    root: &Path,
    target: &Path,
) -> Result<(), LanguageExtensionError> {
    fs::create_dir_all(root)?;
    let staging = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(root)?;
    unpack(archive, staging.path())?;
    check_manifest(staging.path(), id)?;
    match fs::rename(staging.path(), target) {
        Ok(()) => {
            // The folder moved; nothing is left for the guard to remove.
            let _kept = staging.keep();
            Ok(())
        }
        // Another download of the same extension finished first.
        Err(_) if target.is_dir() => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The request's error, without the URL and its query, which the tab's warning shows.
fn request_error(error: reqwest::Error) -> LanguageExtensionError {
    LanguageExtensionError::Request(error.without_url())
}

fn unsafe_archive(error: impl ToString) -> LanguageExtensionError {
    LanguageExtensionError::UnsafeArchive(error.to_string())
}

fn unpack(archive: &[u8], dir: &Path) -> Result<(), LanguageExtensionError> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut unpacked = 0_u64;
    for (index, entry) in tar.entries().map_err(unsafe_archive)?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(LanguageExtensionError::TooLarge);
        }
        let mut entry = entry.map_err(unsafe_archive)?;
        let path = relative(&entry.path_bytes())?;
        if !entry.header().entry_type().is_file() || !kept(&path) {
            continue;
        }
        let size = entry.header().size().map_err(unsafe_archive)?;
        unpacked = unpacked.saturating_add(size);
        if unpacked > MAX_UNPACKED_BYTES {
            return Err(LanguageExtensionError::TooLarge);
        }
        let file = dir.join(&path);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut contents = Vec::new();
        (&mut entry).take(size).read_to_end(&mut contents)?;
        fs::write(file, contents)?;
    }
    Ok(())
}

/// The entry's path without `./`, refused when it is absolute or climbs out with `..`.
fn relative(name: &[u8]) -> Result<PathBuf, LanguageExtensionError> {
    let name = std::str::from_utf8(name).map_err(unsafe_archive)?;
    let mut path = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(unsafe_archive(name));
            }
        }
    }
    Ok(path)
}

/// Whether the Trama keeps the entry: the manifest, a grammar, or a language's config or query.
fn kept(path: &Path) -> bool {
    let parts: Vec<&str> = path.iter().filter_map(|part| part.to_str()).collect();
    let extension = path.extension().and_then(|extension| extension.to_str());
    matches!(
        (parts.as_slice(), extension),
        (["extension.toml" | "extension.json"], _)
            | (["grammars", _], Some("wasm"))
            | (["languages", _, _], Some("toml" | "scm"))
    )
}

#[derive(Deserialize)]
struct Manifest {
    id: Option<String>,
}

/// Checks that the manifest is there and, when it names an ID, that it names this extension.
fn check_manifest(dir: &Path, id: &str) -> Result<(), LanguageExtensionError> {
    let manifest: Manifest = if let Ok(text) = fs::read_to_string(dir.join("extension.toml")) {
        toml::from_str(&text).map_err(unsafe_archive)?
    } else if let Ok(text) = fs::read_to_string(dir.join("extension.json")) {
        serde_json::from_str(&text).map_err(unsafe_archive)?
    } else {
        return Err(LanguageExtensionError::NoManifest);
    };
    match manifest.id {
        Some(found) if found != id => Err(LanguageExtensionError::ForeignManifest(found)),
        _ => Ok(()),
    }
}

/// The languages and grammars of the kept extension.
fn scan(id: &str, dir: &Path) -> Result<LanguageExtension, LanguageExtensionError> {
    let mut languages: Vec<PathBuf> = entries(&dir.join("languages"))?
        .into_iter()
        .filter(|language| language.join("config.toml").is_file())
        .collect();
    languages.sort();
    let mut grammars: Vec<(String, PathBuf)> = entries(&dir.join("grammars"))?
        .into_iter()
        .filter(|file| {
            file.extension()
                .is_some_and(|extension| extension == "wasm")
        })
        .filter_map(|file| Some((file.file_stem()?.to_str()?.to_owned(), file)))
        .collect();
    grammars.sort();
    Ok(LanguageExtension {
        id: id.to_owned(),
        languages,
        grammars,
    })
}

/// The paths in the folder; none when it does not exist.
fn entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(read) => read.map(|entry| Ok(entry?.path())).collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}
