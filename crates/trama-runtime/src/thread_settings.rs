//! A versão de cada arquivo de settings que vale numa thread (I69 do grill do M4b).
//!
//! A thread guarda no banco a última versão aceita de cada arquivo de settings que ela lê: os do
//! Trama, inteiros, e a parte que o Trama lê de cada arquivo do Claude Code. A rodada compara a
//! versão de agora de cada arquivo com a aceita ([`perceive`]). Um arquivo que a thread ainda não
//! leu, como numa thread nova, é aceito como está; uma diferença vira uma mudança, que o
//! `ConfigChange` decide ([`crate::config_change`]). A mudança que passa é aceita. A barrada fica
//! gravada ao lado da aceita, e a thread segue com a aceita: o processo não pergunta de novo
//! enquanto o arquivo não mudar, e um processo novo pergunta de novo no primeiro turno dela, até um
//! hook deixá-la passar.
//!
//! Fora de uma rodada, o arquivo que tem a versão barrada também vale na versão aceita
//! ([`overlay`]); uma mudança que a rodada ainda não decidiu vale como está, como antes da I69.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};
use trama_core::ThreadId;
use trama_db::{AcceptedSettings, DbError};
use trama_extensions::{ClaudeFile, ClaudeFiles};

use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::settings::{Scope, Source};
use crate::{RuntimeError, Settings};

/// Um arquivo de settings cuja versão de agora é outra que a aceita pela thread, com as settings
/// das duas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub source: Source,
    pub file: PathBuf,
    /// As settings da versão que a thread aceitou.
    pub previous: Map<String, Value>,
    /// As settings da versão de agora.
    pub current: Map<String, Value>,
}

/// O arquivo de uma versão: a thread, a fonte e o caminho.
type Place = (ThreadId, &'static str, PathBuf);

/// As versões que um hook `ConfigChange` barrou neste processo, por thread e por arquivo: a
/// mesma versão não volta a perguntar no processo.
#[derive(Debug, Default)]
pub struct Barred(Mutex<HashMap<Place, Map<String, Value>>>);

impl Barred {
    /// Guarda que a mudança foi barrada na thread.
    pub fn bar(&self, thread: ThreadId, change: &Changed) {
        let place = (thread, key(&change.source), change.file.clone());
        self.lock().insert(place, change.current.clone());
    }

    /// Esquece a versão barrada do arquivo, cuja mudança passou.
    fn forget(&self, thread: ThreadId, source: &Source, file: &Path) {
        self.lock()
            .remove(&(thread, key(source), file.to_path_buf()));
    }

    /// Se a versão de agora do arquivo é a que a thread barrou neste processo.
    fn holds(
        &self,
        thread: ThreadId,
        source: &Source,
        file: &Path,
        current: &Map<String, Value>,
    ) -> bool {
        self.lock()
            .get(&(thread, key(source), file.to_path_buf()))
            .is_some_and(|barred| barred == current)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Place, Map<String, Value>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// O nome da fonte no banco.
const fn key(source: &Source) -> &'static str {
    match source {
        Source::Trama(Scope::Instance) => "instance",
        Source::Trama(Scope::Workspace) => "workspace",
        Source::Claude(ClaudeFile::Local(_)) => "claude_local",
        Source::Claude(ClaudeFile::Project(_)) => "claude_project",
        Source::Claude(ClaudeFile::User(_)) => "claude_user",
        Source::Claude(ClaudeFile::McpLocal { .. }) => "mcp_local",
        Source::Claude(ClaudeFile::McpProject(_)) => "mcp_project",
        Source::Claude(ClaudeFile::McpUser(_)) => "mcp_user",
    }
}

/// A fonte do arquivo pelo nome dela no banco, com o checkout da thread; `None` num nome que este
/// binário não conhece.
fn source(key: &str, file: &Path, checkout: &Path) -> Option<Source> {
    let file = file.to_path_buf();
    Some(match key {
        "instance" => Source::Trama(Scope::Instance),
        "workspace" => Source::Trama(Scope::Workspace),
        "claude_local" => Source::Claude(ClaudeFile::Local(file)),
        "claude_project" => Source::Claude(ClaudeFile::Project(file)),
        "claude_user" => Source::Claude(ClaudeFile::User(file)),
        "mcp_local" => Source::Claude(ClaudeFile::McpLocal {
            file,
            checkout: checkout.to_path_buf(),
        }),
        "mcp_project" => Source::Claude(ClaudeFile::McpProject(file)),
        "mcp_user" => Source::Claude(ClaudeFile::McpUser(file)),
        _ => return None,
    })
}

/// A versão de agora de cada arquivo que a rodada lê: os do Trama e os do Claude Code que valem;
/// um arquivo do Claude Code que não vale fica de fora da comparação, como fica dos hooks.
fn current(
    settings: &Settings,
    claude: &ClaudeFiles,
) -> Vec<(Source, PathBuf, Map<String, Value>)> {
    let trama = settings
        .files()
        .map(|(scope, file, values)| (Source::Trama(scope), file.to_path_buf(), values.clone()));
    let claude = claude.files.iter().filter_map(|(file, read)| {
        let values = read.as_ref().ok()?.clone();
        Some((
            Source::Claude(file.clone()),
            file.file().to_path_buf(),
            values,
        ))
    });
    trama.chain(claude).collect()
}

/// As versões que a thread aceitou; nenhuma numa thread que ainda não está no banco.
async fn accepted(inner: &Inner, thread: ThreadId) -> Result<Vec<AcceptedSettings>, RuntimeError> {
    inner
        .db
        .run(move |db| match db.accepted_settings(thread) {
            Err(DbError::NotFound { .. }) => Ok(Vec::new()),
            accepted => accepted,
        })
        .await
}

/// Compara a versão de agora de cada arquivo com a que a thread aceitou e devolve as settings da
/// rodada e as mudanças para o `ConfigChange`. Um arquivo que a thread ainda não aceitou é aceito
/// como está, e um que tem de novo a versão que ela barrou neste processo fica na aceita.
pub async fn perceive(
    context: &TurnContext,
    mut settings: Settings,
    claude: &ClaudeFiles,
) -> Result<(Settings, Vec<Changed>), RuntimeError> {
    let thread = context.turn.thread_id;
    let known = accepted(&context.inner, thread).await?;
    let mut fresh = Vec::new();
    let mut changed = Vec::new();
    for (source, file, current) in current(&settings, claude) {
        let found = known
            .iter()
            .find(|accepted| accepted.source == key(&source) && accepted.file == file);
        match found {
            None => fresh.push((source, file, current)),
            Some(accepted) if accepted.settings == current => {}
            Some(accepted) if context.inner.barred.holds(thread, &source, &file, &current) => {
                settings = settings.replacing(&source, &file, &accepted.settings);
            }
            Some(accepted) => changed.push(Changed {
                source,
                file,
                previous: accepted.settings.clone(),
                current,
            }),
        }
    }
    accept(&context.inner, thread, fresh).await?;
    Ok((settings, changed))
}

/// Grava que a thread aceitou estas versões.
pub async fn accept(
    inner: &Inner,
    thread: ThreadId,
    versions: Vec<(Source, PathBuf, Map<String, Value>)>,
) -> Result<(), RuntimeError> {
    if versions.is_empty() {
        return Ok(());
    }
    let rows: Vec<AcceptedSettings> = versions
        .into_iter()
        .map(|(source, file, settings)| {
            inner.barred.forget(thread, &source, &file);
            AcceptedSettings {
                source: key(&source).to_owned(),
                file,
                settings,
                barred: None,
            }
        })
        .collect();
    inner
        .db
        .write(thread, move |db, version| {
            db.accept_settings(thread, &rows, version)
        })
        .await
}

/// Grava que um hook barrou a mudança na thread: o processo não pergunta de novo pela mesma
/// versão, e os hooks de fora de uma rodada, também em outro processo, seguem com a aceita.
pub async fn bar(inner: &Inner, thread: ThreadId, change: &Changed) -> Result<(), RuntimeError> {
    inner.barred.bar(thread, change);
    let (source, file, barred) = (
        key(&change.source),
        change.file.clone(),
        change.current.clone(),
    );
    inner
        .db
        .write(thread, move |db, version| {
            db.bar_settings(thread, source, &file, &barred, version)
        })
        .await
}

/// As settings com a versão aceita de cada arquivo que tem agora a versão que um hook barrou na
/// thread, para os hooks de fora de uma rodada não rodarem a mudança barrada.
pub async fn overlay(
    inner: &Inner,
    thread: ThreadId,
    checkout: &Path,
    mut settings: Settings,
) -> Result<Settings, RuntimeError> {
    for accepted in accepted(inner, thread).await? {
        let Some(barred) = &accepted.barred else {
            continue;
        };
        let Some(source) = source(&accepted.source, &accepted.file, checkout) else {
            continue;
        };
        if now(&settings, &source, &accepted.file).as_ref() == Some(barred) {
            settings = settings.replacing(&source, &accepted.file, &accepted.settings);
        }
    }
    Ok(settings)
}

/// A versão de agora do arquivo nas settings; `None` num arquivo do Claude Code que não vale ou
/// num do Trama fora das camadas.
fn now(settings: &Settings, source: &Source, file: &Path) -> Option<Map<String, Value>> {
    match source {
        Source::Trama(_) => settings
            .files()
            .find(|(_, layer, _)| *layer == file)
            .map(|(_, _, values)| values.clone()),
        Source::Claude(claude) => {
            let read = settings.claude().read(vec![claude.clone()]);
            read.files.into_iter().next()?.1.ok()
        }
    }
}
