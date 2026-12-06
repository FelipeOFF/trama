//! The languages of the file tabs (#200), in one registry for the app.
//!
//! They are Zed's built-in tree-sitter grammars, with the highlight, outline and injection queries
//! each one ships. There is no language server: the colors, the outline and the breadcrumb come
//! from tree-sitter alone.

use std::path::Path;
use std::sync::Arc;

use gpui::{App, Global};
use language::{Language, LanguageRegistry, LoadedLanguage};
use theme::ActiveTheme as _;

/// The languages of Zed's `grammars` crate, by the folder that holds each one's queries.
const NAMES: &[&str] = &[
    "bash",
    "c",
    "cpp",
    "css",
    "diff",
    "gitcommit",
    "go",
    "gomod",
    "gowork",
    "javascript",
    "jsdoc",
    "json",
    "jsonc",
    "markdown",
    "markdown-inline",
    "python",
    "regex",
    "rust",
    "tsx",
    "typescript",
    "yaml",
];

struct Languages(Arc<LanguageRegistry>);

impl Global for Languages {}

/// Sets up the registry, with the theme's colors; after the theme.
pub fn init(cx: &mut App) {
    let registry = Arc::new(LanguageRegistry::new(cx.background_executor().clone()));
    registry.register_native_grammars(grammars::native_grammars());
    for &name in NAMES {
        let config = grammars::load_config(name);
        registry.register_language(
            config.name.clone(),
            config.grammar.clone(),
            config.matcher.clone(),
            config.hidden,
            None,
            Arc::new(move || {
                let config = config.clone();
                Box::pin(async move {
                    Ok(LoadedLanguage {
                        config,
                        queries: grammars::load_queries(name),
                        context_provider: None,
                        toolchain_provider: None,
                        manifest_name: None,
                    })
                })
            }),
        );
    }
    registry.set_theme(cx.theme().clone());
    cx.set_global(Languages(registry));
}

/// The app's registry of languages.
pub fn registry(cx: &App) -> Arc<LanguageRegistry> {
    Arc::clone(&cx.global::<Languages>().0)
}

/// The language of the file at `path`, by its name, once loaded; none for a file the registry
/// does not know.
pub fn for_path(
    registry: &Arc<LanguageRegistry>,
    path: &Path,
) -> impl std::future::Future<Output = Option<Arc<Language>>> + use<> {
    let id = registry.language_for_file_path(path);
    let loading = id.map(|id| registry.load_language(id));
    async move {
        match loading?.await {
            Ok(Ok(language)) => Some(language),
            Ok(Err(error)) => {
                tracing::warn!(%error, "a language of the file tabs does not load");
                None
            }
            Err(_) => None,
        }
    }
}
