//! As skills no turno de provider (I10, I22 e I53 do grill do M4b).
//!
//! No começo de cada turno, o catálogo é lido das pastas de [`DIRECTORIES_SETTING`], com as do
//! projeto procuradas na raiz do checkout e na de cada repositório da thread. O prompt de sistema
//! lista as skills que o modelo pode invocar, dentro de [`LISTING_BUDGET_SETTING`] da janela do
//! modelo, cortando primeiro as descrições das skills menos invocadas em todas as threads. A tool
//! `skill` carrega uma skill desse mesmo catálogo e grava a invocação na thread; sem nenhuma skill
//! para o modelo, a tool e a listagem ficam de fora do turno.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use trama_core::{ThreadId, Turn, TurnId};
use trama_extensions::skills::DEFAULT_DIRECTORIES;
use trama_extensions::{Catalog, Homes, SkillDirectory};

use crate::bridge::Bridge;
use crate::runtime::Inner;
use crate::tools::skill;
use crate::{RuntimeError, Settings, SettingsError, system_prompt};

/// A setting das pastas de skills, pessoais e do projeto.
pub const DIRECTORIES_SETTING: &str = "skills.directories";

/// A setting da fração da janela do modelo que a listagem das skills ocupa.
pub const LISTING_BUDGET_SETTING: &str = "skills.listing_budget";

/// O padrão de [`LISTING_BUDGET_SETTING`]: 1% da janela, como no Claude Code.
const LISTING_BUDGET: f64 = 0.01;

/// A janela do orçamento quando o catálogo do provider não informa a do modelo.
const FALLBACK_WINDOW: u64 = 200_000;

/// Quantos caracteres da listagem contam como um token.
const CHARS_PER_TOKEN: f64 = 4.0;

const INTRO: &str = "Skills are folders of instructions for specific kinds of tasks, from the \
                     person's own folders (`personal`) or from the project (`project`). When a \
                     task matches the description of a skill below, load the skill with the \
                     `skill` tool before starting the task, then follow its instructions. Only \
                     the skills listed here are available.";

/// O que as settings decidem nas skills de um turno.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillSettings {
    /// As entradas de [`DIRECTORIES_SETTING`], na ordem.
    pub directories: Vec<String>,
    /// A fração da janela de [`LISTING_BUDGET_SETTING`].
    pub listing_budget: f64,
}

impl SkillSettings {
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self {
            directories: settings.get(DIRECTORIES_SETTING)?.unwrap_or_else(|| {
                DEFAULT_DIRECTORIES
                    .iter()
                    .map(|entry| (*entry).to_owned())
                    .collect()
            }),
            listing_budget: settings
                .get(LISTING_BUDGET_SETTING)?
                .unwrap_or(LISTING_BUDGET),
        })
    }

    /// As pastas das entradas, com `~` trocado pelo HOME do runtime.
    pub fn directories(&self, home: Option<&Path>) -> Vec<SkillDirectory> {
        let homes = home.map(Homes::new);
        SkillDirectory::all(homes.as_ref(), &self.directories)
    }

    /// O orçamento da listagem em caracteres, numa janela de `window` tokens.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "O orçamento é uma estimativa: a janela cabe num f64, e o produto, não \
                  negativo pelo schema, é truncado para caracteres."
    )]
    fn budget(&self, window: Option<u64>) -> usize {
        let window = window.unwrap_or(FALLBACK_WINDOW) as f64;
        (window * CHARS_PER_TOKEN * self.listing_budget) as usize
    }
}

/// As skills de um turno: o catálogo que o prompt de sistema listou e onde a tool `skill` grava
/// as invocações.
#[derive(Debug, Clone)]
pub struct TurnSkills {
    catalog: Arc<Catalog>,
    db: Bridge,
    thread: ThreadId,
    turn: TurnId,
}

impl TurnSkills {
    /// O conteúdo da skill para o modelo, com a invocação gravada na thread, ou o erro da tool
    /// quando o modelo não pode carregá-la.
    pub async fn load(&self, name: &str) -> Result<String, String> {
        let skill = self
            .catalog
            .get(name)
            .filter(|skill| skill.model_invocable)
            .ok_or_else(|| skill::unknown(name))?;
        let (turn, recorded, file) = (self.turn, name.to_owned(), skill.file.clone());
        self.db
            .write(self.thread, move |db, version| {
                db.record_skill_invocation(turn, &recorded, &file, version)
            })
            .await
            .map_err(|error| format!("The skill `{name}` couldn't be loaded: {error}"))?;
        Ok(format!(
            "<skill_content name=\"{}\">\nThe skill's folder is `{}`; relative paths in these \
             instructions start there.\n\n{}\n</skill_content>",
            skill.name,
            skill.dir().display(),
            skill.body
        ))
    }
}

/// O catálogo de skills do turno e a seção do prompt de sistema que as lista, ou `None` quando o
/// modelo não pode invocar nenhuma.
pub async fn for_turn(
    inner: &Inner,
    turn: &Turn,
    settings: &SkillSettings,
    window: Option<u64>,
) -> Result<(TurnSkills, Option<String>), RuntimeError> {
    let thread = turn.thread_id;
    let (place, invocations) = inner
        .db
        .run(move |db| {
            Ok((
                system_prompt::place(db, thread)?,
                db.skill_invocation_counts()?,
            ))
        })
        .await?;
    let roots = std::iter::once(place.root)
        .chain(place.repositories)
        .collect();
    let catalog = load(inner, settings, roots).await?;
    let section = catalog
        .listing(settings.budget(window), &invocations)
        .map(|listing| format!("## Skills\n\n{INTRO}\n\n{listing}"));
    let skills = TurnSkills {
        catalog: Arc::new(catalog),
        db: inner.db.clone(),
        thread,
        turn: turn.id,
    };
    Ok((skills, section))
}

/// O catálogo das pastas das settings, com as do projeto procuradas em cada raiz, lido fora do
/// runtime async.
async fn load(
    inner: &Inner,
    settings: &SkillSettings,
    roots: Vec<PathBuf>,
) -> Result<Catalog, RuntimeError> {
    let directories = settings.directories(inner.home.as_deref());
    tokio::task::spawn_blocking(move || {
        let roots: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
        Catalog::load(&directories, &roots)
    })
    .await
    .map_err(|_| RuntimeError::Stopped)
}
