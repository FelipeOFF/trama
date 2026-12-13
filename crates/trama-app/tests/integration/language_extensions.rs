//! The languages the app does not bring (#225), in the GPUI test context: a file whose language
//! has a recommended Zed extension opens as plain text, the app downloads the extension from the
//! extensions API of the settings and highlights the file without a restart, and the next file of
//! the language needs no download. Offline, the file stays plain with a warning, and opening it
//! again once the API answers highlights it. The API is a fake on the tests' local server.
//!
//! The fake extension's language uses the app's own JSON grammar, so the test needs neither the
//! internet nor a WebAssembly grammar.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write as _;

use gpui::{Entity, TestAppContext, VisualTestContext};
use trama_app::file_tab::{FileTab, LANGUAGE_INSTALL_FAILED};
use trama_app::{CloseAllTabs, TramaWindow};

use crate::common::{Env, Piece, Reply, shows, until};
use crate::file_pane::{active, open_in_tree, open_tree, tabs, write};

const DOWNLOAD: &str = "/extensions/toml/download";

/// A gzipped tar with the files.
fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, name, contents.as_bytes())
            .unwrap();
    }
    let tar = builder.into_inner().unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&tar).unwrap();
    gzip.finish().unwrap()
}

/// The TOML extension, with a language that parses with the app's JSON grammar and colors its
/// strings.
fn toml_extension() -> Reply {
    let mut reply = Reply::text(200, "");
    reply.body = vec![Piece::Bytes(archive(&[
        (
            "extension.toml",
            "id = \"toml\"\nname = \"TOML\"\nversion = \"1.1.0\"\n",
        ),
        (
            "languages/toml/config.toml",
            "name = \"TOML\"\ngrammar = \"json\"\npath_suffixes = [\"toml\"]\n",
        ),
        ("languages/toml/highlights.scm", "(string) @string\n"),
    ]))];
    reply
}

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

    // With the API back, opening the file again installs the extension.
    env.server.always("GET", DOWNLOAD, toml_extension());
    use_api(&env, &env.server.base_url());
    cx.dispatch_action(CloseAllTabs);
    until(cx, |cx| tabs(&window, cx).is_empty());
    open_in_tree(&window, cx, "Cargo.toml");
    until(cx, |cx| language(&window, cx).as_deref() == Some("TOML"));
    assert!(!shows(cx, "file-language-error".to_owned()));
}
