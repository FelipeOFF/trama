//! The languages of the file tabs (#200), in one registry for the app.
//!
//! They are Zed's built-in tree-sitter grammars, with the highlight, outline and injection queries
//! each one ships. There is no language server: the colors, the outline and the breadcrumb come
//! from tree-sitter alone.
//!
//! A file can have a recommended Zed extension (#225). The runtime supplies cached and downloaded packages, and
//! the app registers their languages and WebAssembly grammars for highlighting and outline.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Weak};

use futures_util::FutureExt as _;
use futures_util::future::Shared;
use gpui::{App, AsyncApp, Global, SharedString, Task};
use language::{
    Language, LanguageConfig, LanguageName, LanguageQueries, LanguageRegistration,
    LanguageRegistry, LoadedLanguage, QueryFile, QueryFileContents,
};
use theme::ActiveTheme as _;
use trama_runtime::{LanguageExtension, LanguageExtensionError};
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
/// The successful value indicates whether it registered a previously unknown extension.
pub type Install = Shared<Task<Result<bool, SharedString>>>;

struct Languages {
    registry: Arc<LanguageRegistry>,
    host: Weak<Host>,
    /// The extensions whose languages are in the registry.
    registered: HashMap<String, RegisteredExtension>,
    installs: HashMap<String, Install>,
}

impl Global for Languages {}

#[derive(Clone, Default)]
struct RegisteredExtension {
    version: Option<String>,
    languages: Vec<LanguageName>,
    grammars: Vec<Arc<str>>,
}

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
        registered: HashMap::new(),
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

/// Starts or joins the work for a recommended or already registered extension.
pub fn install_for(path: &Path, language: Option<&LanguageName>, cx: &mut App) -> Option<Install> {
    let languages = cx.global::<Languages>();
    let host = languages.host.upgrade()?;
    let id = match language {
        Some(language) => languages.owner(language)?.to_owned(),
        None if languages.registry.language_for_file_path(path).is_some() => return None,
        None => suggested_extension(path)?,
    };
    if let Some(install) = languages.installs.get(&id) {
        return Some(install.clone());
    }
    let previous = languages.registered.get(&id).cloned();
    let task = cx.spawn({
        let id = id.clone();
        async move |cx| {
            let result = install_or_refresh(&host, &id, previous, cx).await;
            cx.update_global(|languages: &mut Languages, _| {
                languages.installs.remove(&id);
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

fn suggested_extension(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let suggested = extension_suggest::suggest_extension(RelPath::from_unix_str(name).ok()?)?;
    Some(suggested.extension_id.to_string())
}

pub(crate) fn is_extension_language(name: &LanguageName, cx: &App) -> bool {
    cx.global::<Languages>().owner(name).is_some()
}

type Package = (LanguageExtension, Vec<LanguageRegistration>);

#[expect(
    clippy::future_not_send,
    reason = "The GPUI registry is updated on the foreground executor"
)]
async fn install_or_refresh(
    host: &Host,
    id: &str,
    previous: Option<RegisteredExtension>,
    cx: &AsyncApp,
) -> Result<bool, SharedString> {
    let registry = cx.read_global(|languages: &Languages, _| Arc::clone(&languages.registry));
    let first_registration = previous.is_none();
    let registered = if let Some(previous) = previous {
        previous
    } else {
        let Some((package, from_cache)) =
            load_package(host, id, registry.grammar_names(), None).await?
        else {
            return Ok(false);
        };
        let registered =
            cx.update_global(|languages: &mut Languages, _| languages.register(package));
        if !from_cache {
            return Ok(true);
        }
        registered
    };
    let mut known_grammars = registry.grammar_names();
    known_grammars.retain(|name| !registered.grammars.contains(name));
    match load_package(host, id, known_grammars, Some(registered.clone())).await {
        Ok(Some((package, _))) => {
            // Finish loading the previous grammars before replacing their registry entries.
            futures_util::future::join_all(
                registered
                    .languages
                    .iter()
                    .map(|name| registry.language_for_name(name.as_ref())),
            )
            .await;
            cx.update_global(|languages: &mut Languages, _| languages.register(package));
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%id, %error, "the recommended extension could not be refreshed");
        }
    }
    Ok(first_registration)
}

async fn load_package(
    host: &Host,
    id: &str,
    known_grammars: Vec<Arc<str>>,
    previous: Option<RegisteredExtension>,
) -> Result<Option<(Package, bool)>, SharedString> {
    let runtime = host.runtime().clone();
    let id = id.to_owned();
    let package = host
        .spawn(async move {
            let read =
                move |extension: &LanguageExtension| read_extension(extension, &known_grammars);
            match previous {
                Some(previous) => runtime
                    .refresh_language_extension_with(&id, previous.version.as_deref(), read)
                    .await
                    .map(|package| package.map(|package| (package, true))),
                None => runtime.language_extension_with(&id, read).await.map(
                    |(extension, languages, from_cache)| Some(((extension, languages), from_cache)),
                ),
            }
        })
        .await
        .map_err(|error| error.to_string())?;
    match package {
        Ok(package) => Ok(package),
        Err(LanguageExtensionError::Disabled) => Ok(None),
        Err(error) => Err(error.to_string().into()),
    }
}

impl Languages {
    fn owner(&self, name: &LanguageName) -> Option<&str> {
        self.registered
            .iter()
            .find(|(_, extension)| extension.languages.contains(name))
            .map(|(id, _)| id.as_str())
    }

    fn register(&mut self, (extension, mut languages): Package) -> RegisteredExtension {
        let previous = self.registered.remove(&extension.id).unwrap_or_default();
        let known_grammars = self.registry.grammar_names();
        let grammars: Vec<_> = extension
            .grammars
            .into_iter()
            .map(|(name, path)| (Arc::<str>::from(name), path))
            .filter(|(name, _)| previous.grammars.contains(name) || !known_grammars.contains(name))
            .collect();
        let grammar_names: Vec<_> = grammars.iter().map(|(name, _)| Arc::clone(name)).collect();
        let removed_grammars: Vec<_> = previous
            .grammars
            .into_iter()
            .filter(|name| !grammar_names.contains(name))
            .collect();
        self.registry.register_wasm_grammars(grammars);
        languages.retain(|entry| self.owner(&entry.name).is_none());
        let mut registered = RegisteredExtension {
            version: extension.version,
            languages: languages.iter().map(|entry| entry.name.clone()).collect(),
            grammars: grammar_names,
        };
        let outcome = self.registry.update_extension_languages(
            &previous.languages,
            &removed_grammars,
            languages,
        );
        let mut statuses = outcome.registrations().iter();
        registered
            .languages
            .retain(|_| statuses.next().is_some_and(|status| status.is_registered()));
        self.registered.insert(extension.id, registered.clone());
        registered
    }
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
