//! The language extensions of the file tabs (#225): Zed's extensions that bring a language, which
//! the app downloads the first time a tab opens a file of a language it does not know.
//!
//! The runtime downloads the extension from the extensions API that
//! `file_pane.language_extensions_url` names (Zed's, by default, as the reference's), keeps only
//! its languages (config and tree-sitter queries) and its grammars (WebAssembly) in
//! `extension-languages/<id>` in the instance directory. Opening a file can also refresh a stale
//! cached extension. The extension's own code (`extension.wasm`) never reaches the disk.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use url::{Host, Url};

use crate::Runtime;
use crate::settings::{Scope, Settings, SettingsError};

/// The setting with the base URL of the extensions API.
pub const URL_SETTING: &str = "file_pane.language_extensions_url";
const ENABLED_SETTING: &str = "file_pane.language_extensions";
const UPDATE_INTERVAL_SETTING: &str = "file_pane.language_extensions_update_interval_seconds";
const DEFAULT_UPDATE_INTERVAL: u64 = 86_400;
const LAST_CHECK: &str = ".last-check";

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
const MAX_UPDATES_BYTES: usize = 1024 * 1024;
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
    pub version: Option<String>,
    /// The folder of each language, with its `config.toml` and its queries, in name order.
    pub languages: Vec<PathBuf>,
    /// Each grammar's name and WebAssembly file, in name order.
    pub grammars: Vec<(String, PathBuf)>,
}

/// Why an extension could not be installed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LanguageExtensionError {
    #[error("automatic language extension downloads are disabled")]
    Disabled,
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
    #[error("the extensions API returned invalid update metadata: {0}")]
    InvalidUpdates(#[source] serde_json::Error),
    #[error("invalid extension version {0:?}")]
    InvalidVersion(String),
    #[error("the extension archive does not match the requested version {0:?}")]
    UnexpectedVersion(String),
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
            .map(|(extension, (), _)| extension)
    }

    /// Reads the language data before publishing a new cache entry. The reader sees temporary
    /// paths on a cache miss, so it must return owned data rather than retain those paths.
    /// The final value indicates whether the package was already cached.
    pub async fn language_extension_with<T: Send + 'static>(
        &self,
        id: &str,
        read: impl Fn(&LanguageExtension) -> Result<T, String> + Send + Clone + 'static,
    ) -> Result<(LanguageExtension, T, bool), LanguageExtensionError> {
        let root = self.instance().dir().join(DIR);
        let dir = root.join(id);
        let lock = self.lock_language_extension(id).await?;
        let id = id.to_owned();
        let cached_id = id.clone();
        let cached_dir = dir.clone();
        let read_cached = read.clone();
        let (lock, cached) = tokio::task::spawn_blocking(move || {
            (
                lock,
                read_cached_extension(&cached_id, &cached_dir, read_cached),
            )
        })
        .await
        .map_err(io::Error::other)?;
        if let Some((extension, data)) = cached {
            return Ok((extension, data, true));
        }
        let settings = self.language_extension_settings()?;
        let base = api_base(&settings)?;
        let archive = download(&base, &id, None).await?;
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            let (extension, data) = install(&archive, &id, &root, &dir, None, read)?;
            Ok((extension, data, false))
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Checks for an update when opening a file whose extension is already cached. Returns a
    /// validated replacement, including a newer cache entry published by another process.
    pub async fn refresh_language_extension_with<T: Send + 'static>(
        &self,
        id: &str,
        registered_version: Option<&str>,
        read: impl FnOnce(&LanguageExtension) -> Result<T, String> + Send + 'static,
    ) -> Result<Option<(LanguageExtension, T)>, LanguageExtensionError> {
        let lock = self.lock_language_extension(id).await?;
        let root = self.instance().dir().join(DIR);
        let dir = root.join(id);
        let manifest = read_manifest(&dir, id)?;
        if manifest.version.as_deref() != registered_version {
            let id = id.to_owned();
            return tokio::task::spawn_blocking(move || {
                let _lock = lock;
                read_package(&id, &dir, None, read).map(Some)
            })
            .await
            .map_err(io::Error::other)?;
        }
        let Some(settings) = self.language_extension_update_settings(&dir)? else {
            return Ok(None);
        };
        let base = api_base(&settings)?;
        let Some(version) = available_version(&base, id, registered_version).await? else {
            mark_checked(&dir)?;
            return Ok(None);
        };
        self.language_extension_settings()?;
        let archive = download(&base, id, Some(&version)).await?;
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            install(&archive, &id, &root, &dir, Some(&version), read).map(Some)
        })
        .await
        .map_err(io::Error::other)?
    }

    async fn lock_language_extension(&self, id: &str) -> Result<File, LanguageExtensionError> {
        if !valid_id(id) {
            return Err(LanguageExtensionError::InvalidId(id.to_owned()));
        }
        let path = self
            .instance()
            .dir()
            .join("extension-language-locks")
            .join(id);
        Ok(tokio::task::spawn_blocking(move || lock_install(&path))
            .await
            .map_err(io::Error::other)??)
    }

    fn language_extension_settings(&self) -> Result<Settings, LanguageExtensionError> {
        let settings = Settings::load([(Scope::Instance, self.instance().settings())])?;
        if !settings.get::<bool>(ENABLED_SETTING)?.unwrap_or(true) {
            return Err(LanguageExtensionError::Disabled);
        }
        Ok(settings)
    }

    fn language_extension_update_settings(
        &self,
        dir: &Path,
    ) -> Result<Option<Settings>, LanguageExtensionError> {
        let settings = match self.language_extension_settings() {
            Err(LanguageExtensionError::Disabled) => return Ok(None),
            result => result?,
        };
        let interval = settings
            .get::<u64>(UPDATE_INTERVAL_SETTING)?
            .unwrap_or(DEFAULT_UPDATE_INTERVAL);
        Ok(update_due(dir, Duration::from_secs(interval)).then_some(settings))
    }
}

fn api_base(settings: &Settings) -> Result<String, SettingsError> {
    Ok(settings
        .get::<String>(URL_SETTING)?
        .unwrap_or_else(|| DEFAULT_URL.to_owned()))
}

fn update_due(dir: &Path, interval: Duration) -> bool {
    fs::metadata(dir.join(LAST_CHECK))
        .and_then(|meta| meta.modified())
        .map_or(true, |checked| {
            checked.elapsed().unwrap_or_default() >= interval
        })
}

fn mark_checked(dir: &Path) -> io::Result<()> {
    File::create(dir.join(LAST_CHECK))?.set_modified(SystemTime::now())
}

fn read_cached_extension<T>(
    id: &str,
    dir: &Path,
    read: impl FnOnce(&LanguageExtension) -> Result<T, String>,
) -> Option<(LanguageExtension, T)> {
    if !dir.is_dir() {
        return None;
    }
    match read_package(id, dir, None, read) {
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

#[derive(Deserialize)]
struct Updates {
    data: Vec<Update>,
}

#[derive(Deserialize)]
struct Update {
    id: String,
    version: String,
}

async fn available_version(
    base: &str,
    id: &str,
    installed: Option<&str>,
) -> Result<Option<String>, LanguageExtensionError> {
    let mut url = endpoint(base, ["updates"])?;
    url.query_pairs_mut().append_pair("ids", id);
    let body = fetch(url, MAX_UPDATES_BYTES).await?;
    let updates: Updates =
        serde_json::from_slice(&body).map_err(LanguageExtensionError::InvalidUpdates)?;
    Ok(updates
        .data
        .into_iter()
        .find(|update| update.id == id)
        .map(|update| update.version)
        .filter(|version| Some(version.as_str()) != installed))
}

async fn download(
    base: &str,
    id: &str,
    version: Option<&str>,
) -> Result<Vec<u8>, LanguageExtensionError> {
    let url = match version {
        Some(version) if valid_version(version) => endpoint(base, [id, version, "download"])?,
        Some(version) => return Err(LanguageExtensionError::InvalidVersion(version.to_owned())),
        None => endpoint(base, [id, "download"])?,
    };
    tracing::info!(%id, "downloading recommended extension");
    fetch(url, MAX_ARCHIVE_BYTES).await
}

fn valid_version(version: &str) -> bool {
    !matches!(version, "" | "." | "..")
        && version.len() <= 128
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+_".contains(&byte))
}

async fn fetch(url: Url, limit: usize) -> Result<Vec<u8>, LanguageExtensionError> {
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
        if archive.len() + chunk.len() > limit {
            return Err(LanguageExtensionError::TooLarge);
        }
        archive.extend_from_slice(&chunk);
    }
    Ok(archive)
}

fn endpoint<const N: usize>(base: &str, route: [&str; N]) -> Result<Url, LanguageExtensionError> {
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
        .push("extensions")
        .extend(route);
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
    version: Option<&str>,
    read: impl FnOnce(&LanguageExtension) -> Result<T, String>,
) -> Result<(LanguageExtension, T), LanguageExtensionError> {
    fs::create_dir_all(root)?;
    let staging = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(root)?;
    unpack(archive, staging.path())?;
    let (extension, languages) = read_package(id, staging.path(), version, read)?;
    mark_checked(staging.path())?;
    if target.is_dir() {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, staging.path(), CWD, target, RenameFlags::EXCHANGE)
            .map_err(io::Error::from)?;
    } else {
        fs::rename(staging.path(), target)?;
    }
    Ok((scan(id, target, extension.version)?, languages))
}

fn read_package<T>(
    id: &str,
    dir: &Path,
    version: Option<&str>,
    read: impl FnOnce(&LanguageExtension) -> Result<T, String>,
) -> Result<(LanguageExtension, T), LanguageExtensionError> {
    let manifest = read_manifest(dir, id)?;
    if let Some(version) = version
        && manifest.version.as_deref() != Some(version)
    {
        return Err(LanguageExtensionError::UnexpectedVersion(
            version.to_owned(),
        ));
    }
    let extension = scan(id, dir, manifest.version)?;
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
    version: Option<String>,
}

/// Checks that the manifest is there and, when it names an ID, that it names this extension.
fn read_manifest(dir: &Path, id: &str) -> Result<Manifest, LanguageExtensionError> {
    let manifest: Manifest = if let Ok(text) = fs::read_to_string(dir.join("extension.toml")) {
        toml::from_str(&text).map_err(unsafe_archive)?
    } else if let Ok(text) = fs::read_to_string(dir.join("extension.json")) {
        serde_json::from_str(&text).map_err(unsafe_archive)?
    } else {
        return Err(LanguageExtensionError::NoManifest);
    };
    match manifest.id {
        Some(found) if found != id => Err(LanguageExtensionError::ForeignManifest(found)),
        _ => Ok(manifest),
    }
}

/// The languages and grammars of the kept extension.
fn scan(
    id: &str,
    dir: &Path,
    version: Option<String>,
) -> Result<LanguageExtension, LanguageExtensionError> {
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
        version,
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
