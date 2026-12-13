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
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use futures_util::FutureExt as _;
use futures_util::future::Shared;
use gpui::{App, BackgroundExecutor, Global, SharedString, Task};
use language::{
    Language, LanguageConfig, LanguageQueries, LanguageRegistry, LoadedLanguage, QueryFile,
    QueryFileContents,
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

/// The future of an extension the runtime installs: the extension, or why it failed.
pub type Installing = Pin<Box<dyn Future<Output = Result<LanguageExtension, String>> + Send>>;

/// What installs an extension by its ID: the host's runtime, in the app.
pub type Installer = Arc<dyn Fn(String) -> Installing + Send + Sync>;

/// An installation in flight, which every tab that waits for it shares.
pub type Install = Shared<Task<Result<(), SharedString>>>;

struct Languages {
    registry: Arc<LanguageRegistry>,
    installer: Option<Installer>,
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
        installer: None,
        registered: HashSet::new(),
        installs: HashMap::new(),
    });
}

/// The app's registry of languages.
pub fn registry(cx: &App) -> Arc<LanguageRegistry> {
    Arc::clone(&cx.global::<Languages>().registry)
}

/// Sets what installs the recommended extensions: the window's host.
pub fn set_installer(installer: Installer, cx: &mut App) {
    cx.global_mut::<Languages>().installer = Some(installer);
}

/// Has the host's runtime install the recommended extensions, on its tokio runtime; an extension
/// asked for while the app closes fails.
pub fn install_with(host: &Arc<Host>, cx: &mut App) {
    let host = Arc::downgrade(host);
    set_installer(
        Arc::new(move |id: String| {
            let handle = host.upgrade().map(|host| {
                let runtime = host.runtime().clone();
                host.spawn(async move {
                    runtime
                        .language_extension(&id)
                        .await
                        .map_err(|error| error.to_string())
                })
            });
            Box::pin(async move {
                match handle {
                    Some(handle) => handle.await.map_err(|error| error.to_string())?,
                    None => Err("the app is closing".to_owned()),
                }
            })
        }),
        cx,
    );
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

/// The installation of the extension recommended for the file at `path`: a new one, or the one
/// already in flight.
///
/// None when the registry knows the file's language, no extension is recommended for it, or the
/// recommended extension is already registered.
pub fn install_for(path: &Path, cx: &mut App) -> Option<Install> {
    let languages = cx.global::<Languages>();
    let installer = languages.installer.clone()?;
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
    let installing = installer(id.clone());
    let task = cx.spawn({
        let id = id.clone();
        async move |cx| {
            let executor = cx.background_executor().clone();
            let result = install(installing, registry, executor).await;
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
    installing: Installing,
    registry: Arc<LanguageRegistry>,
    executor: BackgroundExecutor,
) -> Result<(), SharedString> {
    let extension = installing.await?;
    let languages = executor
        .spawn(async move {
            let languages = extension
                .languages
                .iter()
                .map(read_language)
                .collect::<Result<Vec<_>, String>>();
            languages.map(|languages| (languages, extension.grammars))
        })
        .await?;
    let (languages, grammars) = languages;
    registry.register_wasm_grammars(
        grammars
            .into_iter()
            .map(|(name, path)| (Arc::from(name.as_str()), path))
            .collect(),
    );
    for language in languages {
        register(&registry, language);
    }
    Ok(())
}

/// A language of an extension: its config and the text of each query it ships.
struct ExtensionLanguage {
    config: LanguageConfig,
    queries: Arc<[(QueryFile, String)]>,
}

fn read_language(dir: &PathBuf) -> Result<ExtensionLanguage, String> {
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
    Ok(ExtensionLanguage {
        config,
        queries: queries.into(),
    })
}

fn register(registry: &LanguageRegistry, language: ExtensionLanguage) {
    let ExtensionLanguage { config, queries } = language;
    registry.register_language(
        config.name.clone(),
        config.grammar.clone(),
        config.matcher.clone(),
        config.hidden,
        None,
        Arc::new(move || {
            let config = config.clone();
            let queries = LanguageQueries::from_files(
                queries
                    .iter()
                    .map(|(query, text)| QueryFileContents::new(*query, Cow::Owned(text.clone()))),
            );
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
    );
}
