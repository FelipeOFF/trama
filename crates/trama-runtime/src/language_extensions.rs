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

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use url::{Host, Url};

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
    #[error("the extension package has no languages")]
    NoLanguages,
    #[error("the extension package cannot be loaded: {0}")]
    InvalidLanguage(String),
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
        self.language_extension_with(id, |_| Ok(()))
            .await
            .map(|(extension, ())| extension)
    }

    /// Reads the language data before publishing a new cache entry. The reader sees temporary
    /// paths on a cache miss, so it must return owned data rather than retain those paths.
    pub async fn language_extension_with<T: Send + 'static>(
        &self,
        id: &str,
        read: impl Fn(&LanguageExtension) -> Result<T, String> + Send + Clone + 'static,
    ) -> Result<(LanguageExtension, T), LanguageExtensionError> {
        if !valid_id(id) {
            return Err(LanguageExtensionError::InvalidId(id.to_owned()));
        }
        let root = self.instance().dir().join(DIR);
        let dir = root.join(id);
        let lock_path = self
            .instance()
            .dir()
            .join("extension-language-locks")
            .join(id);
        let id = id.to_owned();
        let cached_id = id.clone();
        let cached_dir = dir.clone();
        let read_cached = read.clone();
        let (lock, cached) = tokio::task::spawn_blocking(move || {
            let lock = lock_install(&lock_path)?;
            let cached = read_cached_extension(&cached_id, &cached_dir, read_cached);
            Ok::<_, io::Error>((lock, cached))
        })
        .await
        .map_err(io::Error::other)??;
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let settings = Settings::load([(Scope::Instance, self.instance().settings())])?;
        let base = settings
            .get::<String>(URL_SETTING)?
            .unwrap_or_else(|| DEFAULT_URL.to_owned());
        let archive = download(&base, &id).await?;
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            install(&archive, &id, &root, &dir, read)
        })
        .await
        .map_err(io::Error::other)?
    }
}

fn read_cached_extension<T>(
    id: &str,
    dir: &Path,
    read: impl FnOnce(&LanguageExtension) -> Result<T, String>,
) -> Option<(LanguageExtension, T)> {
    if !dir.is_dir() {
        return None;
    }
    match read_package(id, dir, read) {
        Ok(package) => Some(package),
        Err(error) => {
            tracing::warn!(%id, %error, "the cached language extension is invalid");
            None
        }
    }
}

fn lock_install(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Keep the file so future callers lock the same inode across processes.
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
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
    let url = endpoint(base, id)?;
    tracing::info!(%id, "downloading recommended extension");
    let client = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(redirect))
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

fn endpoint(base: &str, id: &str) -> Result<Url, LanguageExtensionError> {
    let mut url =
        Url::parse(base).map_err(|error| LanguageExtensionError::InvalidUrl(error.to_string()))?;
    if !valid_api_url(&url) || url.query().is_some() || url.fragment().is_some() {
        return Err(LanguageExtensionError::InvalidUrl(
            "expected an HTTPS base URL or a local HTTP URL, without credentials, query or fragment"
                .to_owned(),
        ));
    }
    url.path_segments_mut()
        .map_err(|()| LanguageExtensionError::InvalidUrl("expected a base path".to_owned()))?
        .pop_if_empty()
        .extend(["extensions", id, "download"]);
    url.query_pairs_mut().extend_pairs(QUERY);
    Ok(url)
}

fn valid_api_url(url: &Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match (url.scheme(), url.host()) {
        ("https", Some(_)) | ("http", Some(Host::Domain("localhost"))) => true,
        ("http", Some(Host::Ipv4(ip))) => ip.is_loopback(),
        ("http", Some(Host::Ipv6(ip))) => ip.is_loopback(),
        _ => false,
    }
}

fn redirect(attempt: reqwest::redirect::Attempt<'_>) -> reqwest::redirect::Action {
    let url = attempt.url();
    let downgrade = url.scheme() == "http"
        && attempt
            .previous()
            .last()
            .is_some_and(|from| from.scheme() == "https");
    if attempt.previous().len() >= 10 || downgrade || !valid_api_url(url) {
        return attempt.error("unsafe or excessive redirect from the extensions API");
    }
    attempt.follow()
}

/// Unpacks what the Trama reads from the archive into a temporary folder of `root`, checks the
/// manifest, and moves the folder to `target` in one step, so a half-written extension is never
/// taken for a kept one.
fn install<T>(
    archive: &[u8],
    id: &str,
    root: &Path,
    target: &Path,
    read: impl FnOnce(&LanguageExtension) -> Result<T, String>,
) -> Result<(LanguageExtension, T), LanguageExtensionError> {
    fs::create_dir_all(root)?;
    let staging = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(root)?;
    unpack(archive, staging.path())?;
    let (_, languages) = read_package(id, staging.path(), read)?;
    if target.is_dir() {
        // Only an invalid cache entry gets this far, and a replacement is ready.
        fs::remove_dir_all(target)?;
    }
    fs::rename(staging.path(), target)?;
    let _kept = staging.keep();
    Ok((scan(id, target)?, languages))
}

fn read_package<T>(
    id: &str,
    dir: &Path,
    read: impl FnOnce(&LanguageExtension) -> Result<T, String>,
) -> Result<(LanguageExtension, T), LanguageExtensionError> {
    check_manifest(dir, id)?;
    let extension = scan(id, dir)?;
    if extension.languages.is_empty() {
        return Err(LanguageExtensionError::NoLanguages);
    }
    let data = read(&extension).map_err(LanguageExtensionError::InvalidLanguage)?;
    Ok((extension, data))
}

/// The request's error, without the URL and its query, which the tab's warning shows.
fn request_error(error: reqwest::Error) -> LanguageExtensionError {
    LanguageExtensionError::Request(error.without_url())
}

fn unsafe_archive(error: impl ToString) -> LanguageExtensionError {
    LanguageExtensionError::UnsafeArchive(error.to_string())
}

fn unpack(archive: &[u8], dir: &Path) -> Result<(), LanguageExtensionError> {
    let mut decoded = flate2::read::GzDecoder::new(archive).take(MAX_UNPACKED_BYTES + 1);
    let result = unpack_entries(&mut decoded, dir);
    if decoded.limit() == 0 {
        return Err(LanguageExtensionError::TooLarge);
    }
    result?;
    // The tar iterator stops at its end marker, before the gzip reader checks the footer.
    io::copy(&mut decoded, &mut io::sink()).map_err(unsafe_archive)?;
    if decoded.limit() == 0 {
        return Err(LanguageExtensionError::TooLarge);
    }
    Ok(())
}

fn unpack_entries(decoded: impl Read, dir: &Path) -> Result<(), LanguageExtensionError> {
    let mut tar = tar::Archive::new(decoded);
    for (index, entry) in tar.entries().map_err(unsafe_archive)?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(LanguageExtensionError::TooLarge);
        }
        let mut entry = entry.map_err(unsafe_archive)?;
        let path = relative(&entry.path_bytes())?;
        if !entry.header().entry_type().is_file() || !kept(&path) {
            continue;
        }
        let file = dir.join(&path);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create_new(file)?;
        io::copy(&mut entry, &mut file).map_err(unsafe_archive)?;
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
