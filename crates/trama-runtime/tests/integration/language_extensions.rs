//! The language extensions of the file tabs (#225): the runtime downloads the extension the app
//! recommends for a file from the extensions API the settings name, keeps its languages and
//! grammars in the instance, and does not download it again. The API is a fake on a local test
//! server; no test reaches the internet.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use common::{Env, Reply, TestServer};
use trama_runtime::LanguageExtensionError;

const DOWNLOAD: &str = "/extensions/toml/download";

const MANIFEST: &str = r#"id = "toml"
name = "TOML"
version = "1.1.0"
schema_version = 1
languages = ["languages/toml"]

[grammars.toml]
repository = "https://github.com/tree-sitter/tree-sitter-toml"
rev = "342d9be207c2dba869b9967124c679b5e6fd0ebe"
"#;

const CONFIG: &str = "name = \"TOML\"\ngrammar = \"toml\"\npath_suffixes = [\"toml\"]\n";

/// A gzipped tar with the entries, by their raw names, so a test can also write a name the
/// `tar` crate would refuse.
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, contents) in entries {
        let mut header = tar::Header::new_old();
        let field = &mut header.as_old_mut().name;
        field[..name.len()].copy_from_slice(name.as_bytes());
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        tar.extend_from_slice(header.as_bytes());
        tar.extend_from_slice(contents);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&tar).unwrap();
    gzip.finish().unwrap()
}

/// The TOML extension as the API serves it: its manifest, the compiled code the Trama does not
/// run, the grammar and the language's config and queries.
fn toml_extension() -> Vec<u8> {
    archive(&[
        ("extension.toml", MANIFEST.as_bytes()),
        ("extension.wasm", b"\0asm code the Trama does not run"),
        ("grammars/toml.wasm", b"\0asm grammar"),
        ("languages/toml/config.toml", CONFIG.as_bytes()),
        ("languages/toml/highlights.scm", b"(string) @string\n"),
        ("languages/toml/outline.scm", b"(table) @item\n"),
    ])
}

fn served(bytes: Vec<u8>) -> Reply {
    let mut reply = Reply::text(200, "");
    reply.headers = vec![("content-type".to_owned(), "application/gzip".to_owned())];
    reply.body = vec![common::Piece::Bytes(bytes)];
    reply
}

fn use_api(env: &Env, url: &str) {
    fs::write(
        env.instance().join("settings.json"),
        format!(r#"{{"file_pane": {{"language_extensions_url": "{url}"}}}}"#),
    )
    .unwrap();
}

fn downloads(server: &TestServer) -> usize {
    server
        .fixed_requests()
        .iter()
        .filter(|request| request.path.starts_with("/extensions/"))
        .count()
}

/// A local URL where nothing listens, as when the machine is offline.
fn closed_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn an_extension_downloads_once_and_stays_in_the_instance() {
    let server = TestServer::start().await;
    server.always("GET", DOWNLOAD, served(toml_extension()));
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());

    let extension = env.runtime.language_extension("toml").await.unwrap();

    let dir = env.instance().join("extension-languages").join("toml");
    assert_eq!(extension.id, "toml");
    assert_eq!(
        extension.languages,
        vec![dir.join("languages").join("toml")]
    );
    assert_eq!(
        extension.grammars,
        vec![("toml".to_owned(), dir.join("grammars").join("toml.wasm"))]
    );
    assert_eq!(
        fs::read_to_string(dir.join("languages/toml/config.toml")).unwrap(),
        CONFIG
    );
    assert_eq!(
        names(&dir.join("languages/toml")),
        ["config.toml", "highlights.scm", "outline.scm"]
    );
    // The extension's own code never reaches the disk: the Trama only reads the languages.
    assert_eq!(
        names(&dir),
        [".last-check", "extension.toml", "grammars", "languages"]
    );
    // Only the extension's folder is left in the cache, without the download's temporary one.
    assert_eq!(names(dir.parent().unwrap()), ["toml"]);

    let request = &server.fixed_requests()[0];
    assert_eq!(
        request.path,
        "/extensions/toml/download?min_schema_version=0&max_schema_version=1\
         &min_wasm_api_version=0.0.1&max_wasm_api_version=999.0.0"
    );

    // The kept extension answers again, also in another process, without a new download.
    let again = env.runtime.language_extension("toml").await.unwrap();
    assert_eq!(again.languages, extension.languages);
    let other = env.other_runtime(&server, |options| options).await;
    let restarted = other.language_extension("toml").await.unwrap();
    assert_eq!(restarted.grammars, extension.grammars);
    assert_eq!(downloads(&server), 1);
}

#[tokio::test]
async fn simultaneous_runtimes_share_the_download() {
    let server = TestServer::start().await;
    server.always("GET", DOWNLOAD, served(toml_extension()));
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());
    let other = env.other_runtime(&server, |options| options).await;

    let (first, second) = tokio::join!(
        env.runtime.language_extension("toml"),
        other.language_extension("toml")
    );

    assert_eq!(first.unwrap(), second.unwrap());
    assert_eq!(downloads(&server), 1);
}

#[tokio::test]
async fn an_incomplete_download_does_not_poison_the_cache() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());

    let mut incomplete = toml_extension();
    incomplete.truncate(incomplete.len() - 8);
    server.always("GET", DOWNLOAD, served(incomplete));
    let result = env.runtime.language_extension("toml").await;
    assert!(matches!(
        result,
        Err(LanguageExtensionError::UnsafeArchive(_))
    ));
    assert!(!env.instance().join("extension-languages/toml").exists());

    server.always("GET", DOWNLOAD, served(toml_extension()));
    assert_eq!(
        env.runtime
            .language_extension("toml")
            .await
            .unwrap()
            .languages
            .len(),
        1
    );
    assert_eq!(downloads(&server), 2);
}

#[tokio::test]
async fn an_invalid_old_cache_entry_is_replaced_after_validation() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let dir = env.instance().join("extension-languages/toml");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("extension.toml"), MANIFEST).unwrap();
    use_api(&env, &server.base_url());
    server.always("GET", DOWNLOAD, served(toml_extension()));

    let extension = env.runtime.language_extension("toml").await.unwrap();

    assert_eq!(extension.languages, [dir.join("languages/toml")]);
    assert_eq!(downloads(&server), 1);
}

#[tokio::test]
async fn a_base_path_and_local_redirect_keep_downloads_on_the_configured_api() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    use_api(&env, &format!("{}/api/", server.base_url()));
    server.always(
        "GET",
        "/api/extensions/toml/download",
        Reply::text(302, "").header("location", "/archive.tar.gz"),
    );
    server.always("GET", "/archive.tar.gz", served(toml_extension()));

    assert_eq!(
        env.runtime
            .language_extension("toml")
            .await
            .unwrap()
            .languages
            .len(),
        1
    );
    let requests = server.fixed_requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0]
            .path
            .starts_with("/api/extensions/toml/download?")
    );
    assert_eq!(requests[1].path, "/archive.tar.gz");
}

#[tokio::test]
async fn url_credentials_and_redirect_cycles_are_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let with_credentials = server.base_url().replace("http://", "http://test:test@");
    use_api(&env, &with_credentials);
    assert!(matches!(
        env.runtime.language_extension("toml").await,
        Err(LanguageExtensionError::InvalidUrl(_))
    ));
    assert_eq!(downloads(&server), 0);

    use_api(&env, &server.base_url());
    server.always(
        "GET",
        DOWNLOAD,
        Reply::text(302, "").header("location", DOWNLOAD),
    );
    assert!(matches!(
        env.runtime.language_extension("toml").await,
        Err(LanguageExtensionError::Request(_))
    ));
    assert!(!env.instance().join("extension-languages/toml").exists());
}

#[tokio::test]
async fn an_unreachable_api_fails_and_a_later_try_downloads() {
    let server = TestServer::start().await;
    server.always("GET", DOWNLOAD, served(toml_extension()));
    let env = Env::new(&server).await;
    use_api(&env, &closed_url());

    let error = env.runtime.language_extension("toml").await.unwrap_err();
    assert!(
        matches!(error, LanguageExtensionError::Request(_)),
        "{error:?}"
    );
    assert!(!env.instance().join("extension-languages/toml").exists());

    use_api(&env, &server.base_url());
    let extension = env.runtime.language_extension("toml").await.unwrap();
    assert_eq!(extension.languages.len(), 1);
    assert_eq!(downloads(&server), 1);
}

#[tokio::test]
async fn an_error_status_is_not_kept() {
    let server = TestServer::start().await;
    server.always("GET", DOWNLOAD, Reply::text(404, "not found"));
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());

    let error = env.runtime.language_extension("toml").await.unwrap_err();
    assert!(
        matches!(error, LanguageExtensionError::Status(404)),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "the extensions API answered with status 404"
    );
    assert!(!env.instance().join("extension-languages/toml").exists());
}

#[tokio::test]
async fn an_unsafe_or_foreign_archive_is_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());
    let escape = env.instance().join("escaped.scm");

    server.always(
        "GET",
        DOWNLOAD,
        served(archive(&[
            ("extension.toml", MANIFEST.as_bytes()),
            ("languages/../../../escaped.scm", b"(x) @x"),
        ])),
    );
    let error = env.runtime.language_extension("toml").await.unwrap_err();
    assert!(
        matches!(error, LanguageExtensionError::UnsafeArchive(_)),
        "{error:?}"
    );
    assert!(!escape.exists());

    server.always(
        "GET",
        DOWNLOAD,
        served(archive(&[(
            "extension.toml",
            MANIFEST.replace("\"toml\"", "\"other\"").as_bytes(),
        )])),
    );
    let error = env.runtime.language_extension("toml").await.unwrap_err();
    assert!(
        matches!(&error, LanguageExtensionError::ForeignManifest(found) if found == "other"),
        "{error:?}"
    );

    server.always(
        "GET",
        DOWNLOAD,
        served(archive(&[("languages/toml/config.toml", b"")])),
    );
    let error = env.runtime.language_extension("toml").await.unwrap_err();
    assert!(
        matches!(error, LanguageExtensionError::NoManifest),
        "{error:?}"
    );

    server.always("GET", DOWNLOAD, served(b"not a gzip".to_vec()));
    let error = env.runtime.language_extension("toml").await.unwrap_err();
    assert!(
        matches!(error, LanguageExtensionError::UnsafeArchive(_)),
        "{error:?}"
    );

    let cache = env.instance().join("extension-languages");
    assert!(names(&cache).is_empty(), "{:?}", names(&cache));
}

#[tokio::test]
async fn an_invalid_id_never_reaches_the_api() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());

    for id in ["", "../toml", "To ml", "toml/x"] {
        let error = env.runtime.language_extension(id).await.unwrap_err();
        assert!(
            matches!(error, LanguageExtensionError::InvalidId(_)),
            "{id}: {error:?}"
        );
    }
    assert_eq!(downloads(&server), 0);
}

#[tokio::test]
async fn a_legacy_json_manifest_is_accepted() {
    let server = TestServer::start().await;
    server.always(
        "GET",
        DOWNLOAD,
        served(archive(&[
            (
                "./extension.json",
                br#"{"name": "TOML", "version": "0.0.1"}"#,
            ),
            ("./languages/toml/config.toml", CONFIG.as_bytes()),
        ])),
    );
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());

    let extension = env.runtime.language_extension("toml").await.unwrap();
    let dir: PathBuf = env.instance().join("extension-languages/toml");
    assert_eq!(extension.languages, vec![dir.join("languages/toml")]);
    assert!(extension.grammars.is_empty());
}

#[tokio::test]
async fn disabling_downloads_keeps_the_cache_and_applies_without_restart() {
    let server = TestServer::start().await;
    server.always("GET", DOWNLOAD, served(toml_extension()));
    let env = Env::new(&server).await;
    let settings = env.instance().join("settings.json");
    let configure = |enabled| {
        fs::write(
            &settings,
            serde_json::json!({
                "file_pane": {
                    "language_extensions_url": server.base_url(),
                    "language_extensions": enabled,
                }
            })
            .to_string(),
        )
        .unwrap();
    };

    configure(false);
    assert!(env.runtime.language_extension("toml").await.is_err());
    assert_eq!(downloads(&server), 0);

    configure(true);
    let cached = env.runtime.language_extension("toml").await.unwrap();
    configure(false);
    assert_eq!(
        env.runtime.language_extension("toml").await.unwrap(),
        cached
    );
    assert_eq!(downloads(&server), 1);
}

const UPDATES: &str = "/extensions/updates";
const VERSIONED_DOWNLOAD: &str = "/extensions/toml/1.0.0/download";

#[tokio::test]
async fn refreshing_an_extension_uses_the_catalog_and_preserves_the_cache_on_failure() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());
    server.always("GET", DOWNLOAD, served(toml_extension()));
    let cache = env.instance().join("extension-languages/toml");
    let manifest = cache.join("extension.toml");
    let version = Some("1.1.0");
    env.runtime.language_extension("toml").await.unwrap();
    assert!(
        env.runtime
            .refresh_language_extension_with("toml", version, |_| Ok(()))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(downloads(&server), 1);

    fs::File::open(cache.join(".last-check"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    server.always(
        "GET",
        UPDATES,
        Reply::text(200, r#"{"data":[{"id":"toml","version":"1.0.0"}]}"#),
    );
    let mut interrupted = toml_extension();
    interrupted.truncate(interrupted.len() - 8);
    server.always("GET", VERSIONED_DOWNLOAD, served(interrupted));
    assert!(
        env.runtime
            .refresh_language_extension_with("toml", version, |_| Ok(()))
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&manifest).unwrap(), MANIFEST);

    server.always("GET", VERSIONED_DOWNLOAD, served(toml_extension()));
    assert!(matches!(
        env.runtime
            .refresh_language_extension_with("toml", version, |_| Ok(()))
            .await,
        Err(LanguageExtensionError::UnexpectedVersion(_))
    ));
    assert_eq!(fs::read_to_string(&manifest).unwrap(), MANIFEST);

    let older = MANIFEST.replace("1.1.0", "1.0.0");
    server.always(
        "GET",
        VERSIONED_DOWNLOAD,
        served(archive(&[
            ("extension.toml", older.as_bytes()),
            ("languages/toml/config.toml", CONFIG.as_bytes()),
        ])),
    );
    let (extension, ()) = env
        .runtime
        .refresh_language_extension_with("toml", version, |_| Ok(()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(extension.version.as_deref(), Some("1.0.0"));
    assert_eq!(fs::read_to_string(manifest).unwrap(), older);
    assert!(!cache.join("grammars").exists());
    assert_eq!(names(cache.parent().unwrap()), ["toml"]);
    assert!(
        env.runtime
            .refresh_language_extension_with("toml", Some("1.0.0"), |_| Ok(()))
            .await
            .unwrap()
            .is_none()
    );
    let requests = server.fixed_requests();
    assert_eq!(requests.len(), 7);
    assert_eq!(
        requests[1].path,
        "/extensions/updates?min_schema_version=0&max_schema_version=1&min_wasm_api_version=0.0.1&max_wasm_api_version=999.0.0&ids=toml"
    );
    assert!(requests[2].path.starts_with(VERSIONED_DOWNLOAD));

    let other = env.other_runtime(&server, |options| options).await;
    let (extension, ()) = other
        .refresh_language_extension_with("toml", version, |_| Ok(()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(extension.version.as_deref(), Some("1.0.0"));
    assert_eq!(downloads(&server), 7);
}

#[tokio::test]
async fn cached_extension_checks_follow_the_live_interval_and_switch() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    use_api(&env, &server.base_url());
    server.always("GET", DOWNLOAD, served(toml_extension()));
    server.always(
        "GET",
        UPDATES,
        Reply::text(
            200,
            r#"{"data":[{"id":"swift","version":"7.0"},{"id":"toml","version":"1.1.0"}]}"#,
        ),
    );
    env.runtime.language_extension("toml").await.unwrap();

    let check = env.instance().join("extension-languages/toml/.last-check");
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_mins(15);
    fs::File::open(&check)
        .unwrap()
        .set_modified(earlier)
        .unwrap();
    let refresh = || {
        env.runtime
            .refresh_language_extension_with("toml", Some("1.1.0"), |_| Ok(()))
    };
    assert!(refresh().await.unwrap().is_none());
    assert_eq!(downloads(&server), 1);
    let configure = |enabled| {
        fs::write(
            env.instance().join("settings.json"),
            serde_json::json!({
                "file_pane": {
                    "language_extensions_url": server.base_url(),
                    "language_extensions": enabled,
                    "language_extensions_update_interval_seconds": 600,
                }
            })
            .to_string(),
        )
        .unwrap();
    };
    configure(false);
    assert!(refresh().await.unwrap().is_none());
    assert_eq!(downloads(&server), 1);
    configure(true);
    assert!(refresh().await.unwrap().is_none());
    assert!(fs::metadata(&check).unwrap().modified().unwrap() > earlier);
    assert!(refresh().await.unwrap().is_none());
    assert_eq!(downloads(&server), 2);
}
