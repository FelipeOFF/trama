//! The languages the app does not bring (#225), in the GPUI test context: a file whose language
//! has a recommended Zed extension opens as plain text, the app downloads the extension from the
//! extensions API of the settings and highlights the file without a restart, and the next file of
//! the language needs no download. Offline, the file stays plain with a warning, and opening it
//! again once the API answers highlights it. The API is a fake on the tests' local server.
//!
//! The server supplies a native-grammar extension and a package with a real TOML Wasm grammar.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write as _;
use std::sync::Arc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::sync::Notify;
use trama_app::file_tab::{FileTab, LANGUAGE_INSTALL_FAILED};
use trama_app::{CloseAllTabs, CloseFile, TramaWindow};

use crate::common::{Env, Piece, Reply, shows, until};
use crate::file_pane::{active, open_in_tree, open_tree, tabs, write};

const DOWNLOAD: &str = "/extensions/toml/download";

/// A gzipped tar with the files.
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, *contents).unwrap();
    }
    let tar = builder.into_inner().unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&tar).unwrap();
    gzip.finish().unwrap()
}

/// The TOML extension, with a language that parses with the app's JSON grammar and colors its
/// strings.
fn toml_extension() -> Reply {
    package(&[
        (
            "extension.toml",
            b"id = \"toml\"\nname = \"TOML\"\nversion = \"1.1.0\"\n",
        ),
        (
            "languages/toml/config.toml",
            b"name = \"TOML\"\ngrammar = \"json\"\npath_suffixes = [\"toml\"]\n",
        ),
        ("languages/toml/highlights.scm", b"(string) @string\n"),
    ])
}

fn package(entries: &[(&str, &[u8])]) -> Reply {
    let mut reply = Reply::text(200, "");
    reply.body = vec![Piece::Bytes(archive(entries))];
    reply
}

fn wasm_extension(grammar: &[u8]) -> Reply {
    wasm_extension_with_outline(grammar, b"(table (bare_key) @name) @item\n")
}

fn wasm_extension_with_outline(grammar: &[u8], outline: &[u8]) -> Reply {
    package(&[
        ("extension.toml", b"id = 'toml'\n"),
        ("grammars/toml.wasm", grammar),
        (
            "languages/toml/config.toml",
            b"name = 'TOML'\ngrammar = 'toml'\npath_suffixes = ['toml']\n",
        ),
        ("languages/toml/highlights.scm", b"(string) @string\n"),
        ("languages/toml/outline.scm", outline),
        (
            "languages/pipfile/config.toml",
            b"name = 'Pipfile'\ngrammar = 'toml'\npath_suffixes = ['Pipfile']\n",
        ),
        ("languages/pipfile/highlights.scm", b"(string) @string\n"),
        ("languages/pipfile/outline.scm", outline),
        (
            "languages/rust/config.toml",
            b"name = 'Rust'\ngrammar = 'toml'\npath_suffixes = ['unknown-extension']\n",
        ),
    ])
}

const TOML_WASM: &[u8] = include_bytes!("../fixtures/toml-grammar/toml.wasm");

fn use_api(env: &Env, url: &str) {
    fs::write(
        env.settings_file(),
        format!(r#"{{"file_pane": {{"language_extensions_url": "{url}"}}}}"#),
    )
    .unwrap();
}

fn downloads(env: &Env) -> usize {
    env.server
        .fixed_requests()
        .iter()
        .filter(|request| request.path.starts_with("/extensions/"))
        .count()
}

fn language(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    active(window, cx).and_then(|tab| tab.read_with(cx, FileTab::language_name))
}

fn colored(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<String> {
    active(window, cx).map_or_else(Vec::new, |tab| tab.read_with(cx, FileTab::highlighted))
}

#[gpui::test]
fn a_file_of_a_language_without_a_grammar_is_highlighted_once_its_extension_arrives(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "{\"name\": \"trama\"}\n");
    write(&env.project(), "other.toml", "{\"x\": \"y\"}\n");
    write(&env.project(), "main.rs", "fn main() {}\n");
    env.server.always("GET", DOWNLOAD, toml_extension());
    use_api(&env, &env.server.base_url());
    let (window, cx) = open_tree(&env, cx);

    // A language the app brings needs nothing from the API.
    open_in_tree(&window, cx, "main.rs");
    assert_eq!(language(&window, cx).as_deref(), Some("Rust"));
    assert_eq!(downloads(&env), 0);

    open_in_tree(&window, cx, "Cargo.toml");
    until(cx, |cx| language(&window, cx).as_deref() == Some("TOML"));
    until(cx, |cx| {
        colored(&window, cx)
            .iter()
            .any(|piece| piece.contains("trama"))
    });
    assert_eq!(downloads(&env), 1);
    assert!(!shows(cx, "file-language-error".to_owned()));

    // The next file of the language uses the registered extension.
    open_in_tree(&window, cx, "other.toml");
    until(cx, |cx| language(&window, cx).as_deref() == Some("TOML"));
    assert_eq!(downloads(&env), 1);
}

#[gpui::test]
fn offline_the_file_stays_plain_and_highlights_once_the_extension_is_available(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "{\"name\": \"trama\"}\n");
    write(&env.project(), "other.toml", "{\"x\": \"y\"}\n");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    drop(listener);
    use_api(&env, &closed);
    let (window, cx) = open_tree(&env, cx);

    open_in_tree(&window, cx, "Cargo.toml");
    until(cx, |cx| {
        active(&window, cx)
            .and_then(|tab| {
                tab.read_with(cx, |tab, _| tab.language_install_error().map(str::to_owned))
            })
            .is_some_and(|error| error.starts_with(LANGUAGE_INSTALL_FAILED))
    });
    assert!(shows(cx, "file-language-error".to_owned()));
    assert_eq!(language(&window, cx), None);
    assert_eq!(
        active(&window, cx)
            .and_then(|tab| tab.read_with(cx, FileTab::text))
            .as_deref(),
        Some("{\"name\": \"trama\"}\n")
    );

    // The open tab picks up the language once another tab installs the extension.
    let first = active(&window, cx).unwrap();
    env.server.always("GET", DOWNLOAD, toml_extension());
    use_api(&env, &env.server.base_url());
    open_in_tree(&window, cx, "other.toml");
    until(cx, |cx| language(&window, cx).as_deref() == Some("TOML"));
    until(cx, |cx| {
        first.read_with(cx, |tab, cx| {
            tab.language_name(cx).as_deref() == Some("TOML")
                && tab.language_install_error().is_none()
        })
    });

    cx.dispatch_action(CloseAllTabs);
    until(cx, |cx| tabs(&window, cx).is_empty());
    open_in_tree(&window, cx, "Cargo.toml");
    until(cx, |cx| language(&window, cx).as_deref() == Some("TOML"));
    assert!(!shows(cx, "file-language-error".to_owned()));
}

#[gpui::test]
fn concurrent_tabs_share_the_wasm_extension_and_update_an_open_outline(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "[package]\nname = 'trama'\n");
    write(&env.project(), "Pipfile", "[packages]\nflask = 'stable'\n");
    write(&env.project(), "closed.toml", "name = 'closed'\n");
    write(&env.project(), "native.rs", "fn native() {}\n");
    let release = Arc::new(Notify::new());
    let mut response = wasm_extension(TOML_WASM);
    response.body.insert(0, Piece::Wait(Arc::clone(&release)));
    env.server.always("GET", DOWNLOAD, response);
    use_api(&env, &env.server.base_url());
    let (window, cx) = open_tree(&env, cx);

    open_in_tree(&window, cx, "closed.toml");
    until(cx, |_| downloads(&env) == 1);
    cx.dispatch_action(CloseFile);
    until(cx, |cx| tabs(&window, cx).is_empty());
    open_in_tree(&window, cx, "Pipfile");
    let pipfile = active(&window, cx).unwrap();
    open_in_tree(&window, cx, "Cargo.toml");
    let cargo = active(&window, cx).unwrap();
    assert_eq!(language(&window, cx), None);
    cargo.update_in(cx, FileTab::toggle_outline);
    until(cx, |cx| shows(cx, "file-outline-picker".to_owned()));
    release.notify_one();

    until(cx, |cx| {
        colored(&window, cx)
            .iter()
            .any(|piece| piece.contains("trama"))
    });
    until(cx, |cx| {
        pipfile.read_with(cx, FileTab::language_name).as_deref() == Some("Pipfile")
    });
    until(cx, |cx| {
        cargo.read_with(cx, |tab, cx| {
            tab.outline_picker().unwrap().read(cx).delegate().labels() == ["package"]
        })
    });
    assert_eq!(
        cargo
            .read_with(cx, |tab, cx| tab.breadcrumb(cx).map(|item| item.text))
            .as_deref(),
        Some("package")
    );
    cx.simulate_keystrokes("escape");
    open_in_tree(&window, cx, "native.rs");
    assert_eq!(language(&window, cx).as_deref(), Some("Rust"));
    assert_eq!(downloads(&env), 1);
}

#[gpui::test]
fn an_invalid_wasm_grammar_leaves_the_next_opening_free_to_retry(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "[package]\nname = 'trama'\n");
    write(&env.project(), "Pipfile", "[packages]\nflask = 'stable'\n");
    env.server
        .always("GET", DOWNLOAD, wasm_extension(b"invalid grammar"));
    use_api(&env, &env.server.base_url());
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "Cargo.toml");
    until(cx, |cx| shows(cx, "file-language-error".to_owned()));
    assert_eq!(language(&window, cx), None);
    assert!(
        !env.settings_file()
            .with_file_name("extension-languages")
            .join("toml")
            .exists()
    );

    env.server
        .always("GET", DOWNLOAD, wasm_extension(TOML_WASM));
    open_in_tree(&window, cx, "Pipfile");
    until(cx, |cx| language(&window, cx).as_deref() == Some("Pipfile"));
    assert_eq!(downloads(&env), 2);
}

#[gpui::test]
fn an_invalid_query_cannot_be_kept_as_a_working_extension(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "[package]\nname = 'trama'\n");
    env.server.always(
        "GET",
        DOWNLOAD,
        wasm_extension_with_outline(TOML_WASM, b"(missing_node) @name\n"),
    );
    use_api(&env, &env.server.base_url());
    let (window, cx) = open_tree(&env, cx);
    let installed = env
        .settings_file()
        .with_file_name("extension-languages")
        .join("toml");

    open_in_tree(&window, cx, "Cargo.toml");
    until(cx, |cx| {
        installed.exists() || shows(cx, "file-language-error".to_owned())
    });
    assert!(!installed.exists());
    assert_eq!(language(&window, cx), None);
}

#[gpui::test]
fn opening_files_after_toggling_language_extensions_uses_the_live_setting(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "{\"name\": \"trama\"}\n");
    write(&env.project(), "other.toml", "{\"x\": \"y\"}\n");
    env.server.always("GET", DOWNLOAD, toml_extension());
    let settings = serde_json::json!({
        "file_pane": {
            "language_extensions_url": env.server.base_url(),
            "language_extensions": false,
        }
    });
    fs::write(env.settings_file(), settings.to_string()).unwrap();
    let (window, cx) = open_tree(&env, cx);

    open_in_tree(&window, cx, "Cargo.toml");
    let first = active(&window, cx).unwrap();
    assert_eq!(language(&window, cx), None);
    assert!(!shows(cx, "file-language-error".to_owned()));

    use_api(&env, &env.server.base_url());
    open_in_tree(&window, cx, "other.toml");
    until(cx, |cx| language(&window, cx).as_deref() == Some("TOML"));
    until(cx, |cx| {
        first.read_with(cx, FileTab::language_name).as_deref() == Some("TOML")
    });
    assert!(!shows(cx, "file-language-error".to_owned()));
    assert_eq!(downloads(&env), 1);
}

#[gpui::test]
fn opening_a_file_checks_a_stale_extension_and_reloads_an_open_tabs_outline(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "Cargo.toml", "[package]\nname = 'trama'\n");
    write(&env.project(), "other.toml", "[other]\nname = 'trama'\n");
    write(&env.project(), "Pipfile", "[packages]\nflask = 'stable'\n");
    let initial_release = Arc::new(Notify::new());
    let mut initial = wasm_extension(TOML_WASM);
    initial
        .body
        .insert(0, Piece::Wait(Arc::clone(&initial_release)));
    env.server.always("GET", DOWNLOAD, initial);
    use_api(&env, &env.server.base_url());
    let (window, cx) = open_tree(&env, cx);

    open_in_tree(&window, cx, "Cargo.toml");
    let first = active(&window, cx).unwrap();
    until(cx, |_| downloads(&env) == 1);
    open_in_tree(&window, cx, "Pipfile");
    let removed = active(&window, cx).unwrap();
    initial_release.notify_one();
    until(cx, |cx| {
        first.read_with(cx, |tab, cx| tab.breadcrumb(cx).is_some())
            && removed.read_with(cx, |tab, cx| tab.breadcrumb(cx).is_some())
    });
    assert_eq!(downloads(&env), 1);

    let cache = env
        .settings_file()
        .with_file_name("extension-languages/toml");
    fs::File::open(cache.join(".last-check"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    env.server.always(
        "GET",
        "/extensions/updates",
        Reply::text(200, r#"{"data":[{"id":"toml","version":"2.0.0"}]}"#),
    );
    let release = Arc::new(Notify::new());
    let mut update = package(&[
        ("extension.toml", b"id = 'toml'\nversion = '2.0.0'\n"),
        ("grammars/toml.wasm", TOML_WASM),
        (
            "languages/toml/config.toml",
            b"name = 'TOML'\ngrammar = 'toml'\npath_suffixes = ['toml']\n",
        ),
        ("languages/toml/highlights.scm", b"(bare_key) @string\n"),
        (
            "languages/toml/outline.scm",
            b"(pair (bare_key) @name) @item\n",
        ),
    ]);
    update.body.insert(0, Piece::Wait(Arc::clone(&release)));
    env.server
        .always("GET", "/extensions/toml/2.0.0/download", update);

    open_in_tree(&window, cx, "other.toml");
    until(cx, |_| downloads(&env) == 3);
    removed.update_in(cx, FileTab::toggle_outline);
    let removed_labels = |cx: &VisualTestContext| {
        removed.read_with(cx, |tab, cx| {
            tab.outline_picker().unwrap().read(cx).delegate().labels()
        })
    };
    assert_eq!(removed_labels(cx), ["packages"]);
    first.update_in(cx, FileTab::toggle_outline);
    let labels = |cx: &VisualTestContext| {
        first.read_with(cx, |tab, cx| {
            tab.outline_picker().unwrap().read(cx).delegate().labels()
        })
    };
    until(cx, |cx| labels(cx) == ["package"]);
    release.notify_one();
    until(cx, |cx| labels(cx) == ["name"]);
    until(cx, |cx| {
        removed.read_with(cx, FileTab::language_name).is_none()
    });
    assert!(removed_labels(cx).is_empty());
    assert!(
        first
            .read_with(cx, FileTab::highlighted)
            .iter()
            .any(|piece| piece == "name")
    );
    assert!(first.read_with(cx, |tab, _| tab.language_install_error().is_none()));
}
