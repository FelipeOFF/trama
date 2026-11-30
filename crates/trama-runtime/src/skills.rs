//! As skills no turno de provider (I10, I22 e I53 do grill do M4b).
//!
//! No começo de cada turno, o catálogo é lido das pastas de [`DIRECTORIES_SETTING`], com as do
//! projeto procuradas na raiz do checkout e na de cada repositório da thread. O prompt de sistema
//! lista as skills que o modelo pode invocar, dentro de [`LISTING_BUDGET_SETTING`] da janela do
//! modelo, cortando primeiro as descrições das skills menos invocadas em todas as threads. A tool
//! `skill` carrega uma skill desse mesmo catálogo e grava a invocação na thread. The turn's catalog
//! also has the built-in `trama-help` (L85), so the listing and the tool are always there, as in
//! the reference, unless the budget cuts the listing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use trama_core::{ThreadId, Turn, TurnId, WorkspaceId};
use trama_db::{ListedRepository, Opened};
use trama_extensions::skills::DEFAULT_DIRECTORIES;
use trama_extensions::{Catalog, Homes, Skill, SkillDirectory, SkillProblem, SkillSource};

use crate::bridge::Bridge;
use crate::plugins::PluginSettings;
use crate::runtime::Inner;
use crate::tools::{ToolSet, skill};
use crate::{Runtime, RuntimeError, Settings, SettingsError, system_prompt};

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
                     person's own folders (`personal`), from the project (`project`), from a \
                     Claude Code plugin (`plugin`, named `plugin:skill`) or shipped with Trama \
                     (`builtin`). When a \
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
    /// Os plugins de onde vêm skills e commands; `None` com as fontes do Claude Code desligadas.
    pub plugins: Option<PluginSettings>,
}

impl SkillSettings {
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self {
            plugins: PluginSettings::read(settings),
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
    /// Se o prompt de sistema do turno listou alguma skill, e a tool `skill` vai ao modelo.
    listed: bool,
    db: Bridge,
    thread: ThreadId,
    turn: TurnId,
}

impl TurnSkills {
    /// As tools do turno com a `skill` só quando o prompt de sistema listou alguma skill.
    pub fn tools(&self, tools: Arc<ToolSet>) -> Arc<ToolSet> {
        if self.listed {
            tools
        } else {
            Arc::new(tools.without(skill::NAME))
        }
    }

    /// O conteúdo da skill para o modelo, com a invocação gravada na thread, ou o erro da tool
    /// quando o modelo não pode carregá-la.
    pub async fn load(&self, name: &str) -> Result<String, String> {
        let skill = self
            .catalog
            .get(name)
            .filter(|skill| skill.model_invocable)
            .ok_or_else(|| skill::unknown(name))?;
        let (turn, recorded, file) = (self.turn, name.to_owned(), skill.file.clone());
        let hooks = skill.hooks.clone();
        self.db
            .write(self.thread, move |db, version| {
                db.record_skill_invocation(turn, &recorded, &file, hooks.as_ref(), version)
            })
            .await
            .map_err(|error| format!("The skill `{name}` couldn't be loaded: {error}"))?;
        Ok(content(skill, &skill.body))
    }
}

/// A skill como o modelo a lê: o corpo `body` dentro de `<skill_content>`, com a pasta de onde
/// valem os caminhos que ele cita. A built-in skill has no folder on disk, so it names none.
pub fn content(skill: &Skill, body: &str) -> String {
    if skill.source == SkillSource::Builtin {
        return format!(
            "<skill_content name=\"{}\">\n{body}\n</skill_content>",
            skill.name
        );
    }
    format!(
        "<skill_content name=\"{}\">\nThe skill's folder is `{}`; relative paths in these \
         instructions start there.\n\n{body}\n</skill_content>",
        skill.name,
        skill.dir().display(),
    )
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
    let mut catalog = load(inner, settings, place.roots()).await?;
    catalog.add_builtin(crate::trama_help::skill());
    let section = catalog
        .listing(settings.budget(window), &invocations)
        .map(|listing| format!("## Skills\n\n{INTRO}\n\n{listing}"));
    let skills = TurnSkills {
        catalog: Arc::new(catalog),
        listed: section.is_some(),
        db: inner.db.clone(),
        thread,
        turn: turn.id,
    };
    Ok((skills, section))
}

/// O catálogo das pastas das settings, com as do projeto procuradas em cada raiz, e o dos plugins
/// habilitados para o checkout da primeira raiz, lido fora do runtime async.
pub async fn load(
    inner: &Inner,
    settings: &SkillSettings,
    roots: Vec<PathBuf>,
) -> Result<Catalog, RuntimeError> {
    let directories = settings.directories(inner.home.as_deref());
    let (plugins, home) = (settings.plugins.clone(), inner.home.clone());
    tokio::task::spawn_blocking(move || {
        let checkout = roots.first().map(PathBuf::as_path);
        let roots: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
        let mut catalog = Catalog::load(&directories, &roots);
        if let Some(plugins) = plugins {
            catalog.add_plugins(plugins.load(home.as_deref(), checkout).enabled());
        }
        catalog
    })
    .await
    .map_err(|_| RuntimeError::Stopped)
}

/// As raízes do projeto de um checkout aberto, como a thread do checkout as veria.
fn checkout_roots(
    opened: &Opened,
    workspace_root: Option<&Path>,
    members: &[trama_db::Member],
) -> Vec<PathBuf> {
    roots(
        &opened.checkout.root,
        workspace_root,
        &opened.repositories,
        members,
    )
}

/// As raízes do projeto do checkout em `root`: a do checkout e, no checkout da raiz do workspace,
/// a de cada repositório e, num workspace virtual, a de cada membro.
pub fn roots(
    root: &Path,
    workspace_root: Option<&Path>,
    repositories: &[ListedRepository],
    members: &[trama_db::Member],
) -> Vec<PathBuf> {
    let at_root = workspace_root == Some(root);
    let repositories = repositories
        .iter()
        .filter(|_| at_root)
        .map(|listed| listed.dir.clone());
    let members = members
        .iter()
        .filter(|_| at_root)
        .map(|member| member.root.clone());
    let mut roots = vec![root.to_path_buf()];
    for dir in repositories.chain(members) {
        if !roots.contains(&dir) {
            roots.push(dir);
        }
    }
    roots
}

impl Runtime {
    /// As skills que um turno de provider num checkout deste diretório veria (I44): as pessoais e,
    /// quando o diretório está num workspace, as do projeto, com as settings dele. O catálogo traz
    /// também o que estava errado nas pastas e nos `SKILL.md`.
    pub async fn skills(&self, dir: impl Into<PathBuf>) -> Result<Catalog, RuntimeError> {
        let (settings_root, roots) = match self.existing_workspace(dir).await? {
            Some(opened) => {
                let workspace = opened.workspace.id;
                let (root, members) = self
                    .inner
                    .db
                    .run(move |db| Ok((db.workspace_root(workspace)?, db.members(workspace)?)))
                    .await?;
                let roots = checkout_roots(&opened, root.as_deref(), &members);
                (root, roots)
            }
            None => (None, Vec::new()),
        };
        let settings = SkillSettings::read(&self.inner.settings(settings_root.as_deref())?)?;
        load(&self.inner, &settings, roots).await
    }
}

/// O que está errado nas skills do workspace: as pessoais e as da raiz e de todos os repositórios
/// dele, com as settings já lidas.
pub async fn problems(
    inner: &Inner,
    settings: &Settings,
    workspace: Option<WorkspaceId>,
) -> Result<Vec<SkillProblem>, RuntimeError> {
    let read = SkillSettings::read(settings)?;
    let roots = workspace_roots(inner, workspace).await?;
    Ok(load(inner, &read, roots).await?.problems().to_vec())
}

/// A raiz do workspace e a de cada repositório dele; nenhuma fora de um workspace.
pub async fn workspace_roots(
    inner: &Inner,
    workspace: Option<WorkspaceId>,
) -> Result<Vec<PathBuf>, RuntimeError> {
    let Some(workspace) = workspace else {
        return Ok(Vec::new());
    };
    inner
        .db
        .run(move |db| {
            let root = db.workspace_root(workspace)?;
            let repositories = db.repositories(workspace)?;
            let members = db.members(workspace)?;
            Ok(root
                .map(|root| {
                    let inside = repositories.iter().map(|listed| listed.dir.clone());
                    let members = members.into_iter().map(|member| member.root);
                    std::iter::once(root).chain(inside).chain(members).collect()
                })
                .unwrap_or_default())
        })
        .await
}
