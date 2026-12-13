//! The languages of the file tabs (#200), in one registry for the app.
//!
//! They are Zed's built-in tree-sitter grammars, with the highlight, outline and injection queries
//! each one ships. There is no language server: the colors, the outline and the breadcrumb come
//! from tree-sitter alone.
//!
//! A file of a language the registry does not know can have a recommended Zed extension, as in the
//! reference (#225): the app has the runtime download it once and registers its languages and
//! WebAssembly grammars here, so the file and every later one of the language are highlighted
//! and outlined without a restart.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Weak};

use futures_util::FutureExt as _;
use futures_util::future::Shared;
use gpui::{App, Global, SharedString, Task};
use language::{
    Language, LanguageConfig, LanguageQueries, LanguageRegistration, LanguageRegistry,
    LoadedLanguage, QueryFile, QueryFileContents,
};
use theme::ActiveTheme as _;
use trama_runtime::LanguageExtension;
use util::rel_path::RelPath;

use crate::host::Host;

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

/// An installation in flight, which every tab that waits for it shares.
pub type Install = Shared<Task<Result<(), SharedString>>>;

struct Languages {
    registry: Arc<LanguageRegistry>,
    host: Weak<Host>,
    /// The extensions whose languages are in the registry.
    registered: HashSet<String>,
    installs: HashMap<String, Install>,
}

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
    cx.set_global(Languages {
        registry,
        host: Weak::new(),
        registered: HashSet::new(),
        installs: HashMap::new(),
    });
}

/// The app's registry of languages.
pub fn registry(cx: &App) -> Arc<LanguageRegistry> {
    Arc::clone(&cx.global::<Languages>().registry)
}

/// Uses the host's runtime to install the recommended extensions.
pub fn install_with(host: &Arc<Host>, cx: &mut App) {
    cx.global_mut::<Languages>().host = Arc::downgrade(host);
}

/// The language of the file at `path`, by its name, once loaded; none for a file the registry
/// does not know.
pub async fn for_path(registry: &Arc<LanguageRegistry>, path: &Path) -> Option<Arc<Language>> {
    let id = registry.language_for_file_path(path)?;
    match registry.load_language(id).await {
        Ok(Ok(language)) => Some(language),
        Ok(Err(error)) => {
            tracing::warn!(%error, "a language of the file tabs does not load");
            None
        }
        Err(_) => None,
    }
}

/// The installation of the extension recommended for the file at `path`: a new one, or the one
/// already in flight.
///
/// None when the registry knows the file's language, no extension is recommended for it, or the
/// recommended extension is already registered.
pub fn install_for(path: &Path, cx: &mut App) -> Option<Install> {
    let languages = cx.global::<Languages>();
    let host = languages.host.upgrade()?;
    if languages.registry.language_for_file_path(path).is_some() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let suggested = extension_suggest::suggest_extension(RelPath::from_unix_str(name).ok()?)?;
    let id = suggested.extension_id.to_string();
    if languages.registered.contains(&id) {
        return None;
    }
    if let Some(install) = languages.installs.get(&id) {
        return Some(install.clone());
    }
    let registry = Arc::clone(&languages.registry);
    let task = cx.spawn({
        let id = id.clone();
        async move |cx| {
            let result = install(&host, &id, registry).await;
            cx.update_global(|languages: &mut Languages, _| {
                languages.installs.remove(&id);
                if result.is_ok() {
                    languages.registered.insert(id.clone());
                }
            });
            if let Err(error) = &result {
                tracing::warn!(%id, %error, "the recommended extension could not be installed");
            }
            result
        }
    });
    let install = task.shared();
    cx.global_mut::<Languages>()
        .installs
        .insert(id, install.clone());
    Some(install)
}

async fn install(
    host: &Host,
    id: &str,
    registry: Arc<LanguageRegistry>,
) -> Result<(), SharedString> {
    let runtime = host.runtime().clone();
    let id = id.to_owned();
    let known_grammars = registry.grammar_names();
    let (extension, languages) = host
        .spawn(async move {
            runtime
                .language_extension_with(&id, move |extension| {
                    read_extension(extension, &known_grammars)
                })
                .await
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())??;
    let known_grammars = registry.grammar_names();
    registry.register_wasm_grammars(
        extension
            .grammars
            .into_iter()
            .filter(|(name, _)| !known_grammars.iter().any(|known| known.as_ref() == name))
            .map(|(name, path)| (Arc::from(name.as_str()), path))
            .collect(),
    );
    registry.update_extension_languages(&[], &[], languages);
    Ok(())
}

fn read_extension(
    extension: &LanguageExtension,
    known_grammars: &[Arc<str>],
) -> Result<Vec<LanguageRegistration>, String> {
    let known: HashSet<&str> = known_grammars.iter().map(Arc::as_ref).collect();
    let mut grammars: HashMap<&str, _> = grammars::native_grammars().into_iter().collect();
    for (name, path) in &extension.grammars {
        if known.contains(name.as_str()) {
            continue;
        }
        let bytes = fs::read(path).map_err(|error| error.to_string())?;
        let grammar = language::with_parser(|parser| {
            let mut store = parser
                .take_wasm_store()
                .ok_or("the parser has no Wasm store")?;
            let result = store.load_language(name, &bytes);
            parser
                .set_wasm_store(store)
                .map_err(|error| error.to_string())?;
            result.map_err(|error| format!("invalid grammar {name}: {error}"))
        })?;
        grammars.insert(name, grammar);
    }
    extension
        .languages
        .iter()
        .map(|dir| {
            let (config, queries) = read_language(dir)?;
            if let Some(name) = config.grammar.as_deref() {
                if let Some(grammar) = grammars.get(name) {
                    Language::new(config.clone(), Some(grammar.clone()))
                        .with_queries(query_files(&queries))
                        .map_err(|error| {
                            format!("invalid queries for {}: {error:#}", config.name)
                        })?;
                } else if !known.contains(name) {
                    return Err(format!("the grammar {name} is missing"));
                }
            }
            Ok(registration(config, queries))
        })
        .collect()
}

fn read_language(dir: &Path) -> Result<(LanguageConfig, Vec<(QueryFile, String)>), String> {
    let file = dir.join("config.toml");
    let text = fs::read_to_string(&file).map_err(|error| error.to_string())?;
    let config: LanguageConfig = toml::from_str(&text)
        .map_err(|error| format!("invalid language config {}: {error}", file.display()))?;
    let mut queries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        let Some(query) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.parse::<QueryFile>().ok())
        else {
            continue;
        };
        queries.push((
            query,
            fs::read_to_string(&path).map_err(|error| error.to_string())?,
        ));
    }
    Ok((config, queries))
}

fn query_files(queries: &[(QueryFile, String)]) -> LanguageQueries {
    LanguageQueries::from_files(
        queries
            .iter()
            .map(|(query, text)| QueryFileContents::new(*query, Cow::Owned(text.clone()))),
    )
}

fn registration(config: LanguageConfig, queries: Vec<(QueryFile, String)>) -> LanguageRegistration {
    LanguageRegistration {
        name: config.name.clone(),
        grammar_name: config.grammar.clone(),
        matcher: config.matcher.clone(),
        hidden: config.hidden,
        load: Arc::new(move || {
            let config = config.clone();
            let queries = query_files(&queries);
            Box::pin(async move {
                Ok(LoadedLanguage {
                    config,
                    queries,
                    context_provider: None,
                    toolchain_provider: None,
                    manifest_name: None,
                })
            })
        }),
    }
}
