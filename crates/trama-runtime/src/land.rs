//! The Merge button (#153, L06, L16, L23): the thread's changes land through a fork of kind `land`
//! that runs a land skill, as in the reference ("Opens a merge subthread for the current thread.").
//!
//! The land skills are the catalog's skills whose frontmatter has `metadata.trama-action: land`.
//! When the catalog has none, the skill Trama ships ([`BUILTIN_LAND_SKILL`]) runs, and the app also
//! offers "Create Merge Skill", a fork that proposes a skill for the project. The skill goes to the
//! fork's agent in the first prompt, as the reference's "The application has attached the following
//! agent skill", with the protocol of the `<land-result>` block.
//!
//! A thread without a project has nothing to land (L42): Merge, "Create Merge Skill" and the
//! list of land skills refuse it with [`RuntimeError::WithoutProject`].
//!
//! The target is the repository's main branch, the default branch of its remote (L63), and the
//! land is done only when the change is on it (L60): the skill reports
//! `landed` once the pull request is merged, with the target's commit, and `failed` otherwise.
//!
//! When a turn of a land thread ends, the last `<land-result>` block of its replies is kept on the
//! thread the fork came from, which shows it, and sets that thread's merge indicator (#143):
//! "Merged Changes" when it landed and "Failed to Merge Changes" when it failed. A turn without
//! the block leaves nothing.

use std::fmt::Write as _;

use trama_core::{LandResult, Thread, ThreadId, TurnId};
use trama_db::ForkKind;
use trama_extensions::{Catalog, SkillAction, SkillSource, builtin_land_skill};

pub use trama_extensions::BUILTIN_LAND_SKILL;

use crate::git;
use crate::runtime::Inner;
use crate::skills::{self, SkillSettings};
use crate::{InstanceEvent, Prompt, Runtime, RuntimeError, Sent, Skill, system_prompt};

/// What "Create Merge Skill" asks the agent, the reference's prompt and how Trama finds the skill.
pub const CREATE_MERGE_SKILL_PROMPT: &str = "Help me create a merge skill for this project. \
Propose how it should work and ask for my approval before creating it. Don't merge any changes \
yet.\n\nThe Merge button discovers skills whose frontmatter contains `metadata: { trama-action: \
land }`. Put the skill in `.trama/skills/<name>/SKILL.md` of the project. It usually commits, \
pushes, opens a pull request, waits for CI and merges the pull request, and it reports \
`landed` only once the change is on the target branch. It ends with a `<land-result \
outcome=\"landed|failed\" target=… commit=… ci-status=…>` block. Once the person approves the \
skill, install only the skill files in the project. This checkout inherits the parent thread's \
work, so prepare a patch containing only the skill files and ask the person to apply it if you \
cannot install them directly.";

/// A skill the Merge button can run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MergeSkill {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
}

impl From<&Skill> for MergeSkill {
    fn from(skill: &Skill) -> Self {
        Self {
            name: skill.name.clone(),
            description: skill.description.clone(),
            source: skill.source,
        }
    }
}

impl MergeSkill {
    pub fn is_project(&self) -> bool {
        self.source == SkillSource::Project
    }
}

/// A fork the Merge button made, with the turn its first prompt opened and that prompt's text.
#[derive(Debug)]
#[non_exhaustive]
pub struct LandFork {
    pub thread: Thread,
    pub sent: Sent,
    pub prompt: String,
}

impl Runtime {
    /// The land skills of the thread's checkout, in name order: the skills of the person, the
    /// project and the plugins marked `trama-action: land`.
    pub async fn merge_skills(&self, thread: ThreadId) -> Result<Vec<MergeSkill>, RuntimeError> {
        let catalog = self.merge_skill_catalog(thread).await?;
        Ok(catalog.land_skills().map(MergeSkill::from).collect())
    }

    async fn merge_skill_catalog(&self, thread: ThreadId) -> Result<Catalog, RuntimeError> {
        self.refuse_without_project(thread).await?;
        let place = self
            .inner
            .db
            .run(move |db| system_prompt::place(db, thread))
            .await?;
        let settings = self.inner.settings(place.workspace_root.as_deref())?;
        let roots = place.roots();
        let catalog =
            skills::load(&self.inner, &SkillSettings::read(&settings)?, roots.clone()).await?;
        if !catalog
            .land_skills()
            .any(|skill| skill.source == SkillSource::Project)
            && catalog
                .problems()
                .iter()
                .any(|problem| roots.iter().any(|root| problem.path.starts_with(root)))
        {
            return Err(RuntimeError::MergeSkillDiscovery);
        }
        Ok(catalog)
    }

    /// Merge (the reference's `LandChanges`): forks the thread through its last finished turn
    /// into a land thread whose first turn runs the land skill `skill`, or the built-in one when
    /// no name is selected and the project has no land skill. A name that is not a land skill refuses with
    /// [`RuntimeError::MergeSkillNotFound`], before any fork is made.
    pub async fn land(
        &self,
        thread: ThreadId,
        skill: Option<String>,
    ) -> Result<LandFork, RuntimeError> {
        let catalog = self.merge_skill_catalog(thread).await?;
        let skill = match skill {
            Some(name) => catalog
                .get(&name)
                .filter(|skill| skill.action == Some(SkillAction::Land))
                .cloned()
                .ok_or(RuntimeError::MergeSkillNotFound { name })?,
            None if !catalog
                .land_skills()
                .any(|skill| skill.source == SkillSource::Project) =>
            {
                builtin_land_skill()
            }
            None => return Err(RuntimeError::MergeSkillsChanged),
        };
        let target = self.default_branch(thread).await?;
        self.fork_with(
            thread,
            ForkKind::Land,
            land_prompt(&skill, target.as_deref()),
        )
        .await
    }

    /// The repository's main branch (L63): the default branch of `origin` as the checkout knows
    /// it (`origin/HEAD`), or else its `main` or `master`, without asking the remote.
    async fn default_branch(&self, thread: ThreadId) -> Result<Option<String>, RuntimeError> {
        let root = self.thread_checkout(thread).await?.root;
        let env = git::environment(self.inner.home.as_deref());
        let found = tokio::task::spawn_blocking(move || {
            let head = git::run(
                &env,
                &root,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )
            .text()
            .and_then(|head| head.strip_prefix("origin/").map(str::to_owned));
            head.or_else(|| {
                ["main", "master"]
                    .into_iter()
                    .find(|branch| {
                        let name = format!("refs/remotes/origin/{branch}");
                        git::run(&env, &root, &["show-ref", "--verify", "--quiet", &name]).success
                    })
                    .map(str::to_owned)
            })
        })
        .await;
        Ok(found.unwrap_or_default())
    }

    /// "Create Merge Skill": forks the thread into one whose first turn proposes a land skill for
    /// the project, with [`CREATE_MERGE_SKILL_PROMPT`].
    pub async fn create_merge_skill(&self, thread: ThreadId) -> Result<LandFork, RuntimeError> {
        self.refuse_without_project(thread).await?;
        self.fork_with(
            thread,
            ForkKind::MergeSkill,
            CREATE_MERGE_SKILL_PROMPT.to_owned(),
        )
        .await
    }

    /// A thread without a project has no checkout to land (L42).
    async fn refuse_without_project(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        let without_project = self
            .inner
            .db
            .run(move |db| db.is_without_project(db.thread(thread)?.workspace_id))
            .await?;
        if without_project {
            return Err(RuntimeError::WithoutProject { thread });
        }
        Ok(())
    }

    async fn fork_with(
        &self,
        thread: ThreadId,
        kind: ForkKind,
        prompt: String,
    ) -> Result<LandFork, RuntimeError> {
        let fork = self.fork(thread, None, kind).await?;
        let (thread, sent) = self
            .prompt_fork_with_retry(fork, Prompt::text(prompt.clone()), Some(&prompt))
            .await?;
        Ok(LandFork {
            thread,
            sent,
            prompt,
        })
    }

    /// The results of the thread's land threads, the oldest first.
    pub async fn land_results(&self, thread: ThreadId) -> Result<Vec<LandResult>, RuntimeError> {
        self.inner.db.run(move |db| db.land_results(thread)).await
    }
}

/// The first prompt of a land thread: the skill, attached by the app, and the result's protocol.
fn land_prompt(skill: &Skill, target: Option<&str>) -> String {
    let mut prompt = format!(
        "Merge this thread's changes with the merge skill `{}`.\n\nThe application has attached \
         the following agent skill. You do not need to reread it:\n\n",
        skill.name
    );
    let _ = writeln!(
        prompt,
        "<skill name=\"{}\" source=\"{}\">\n{}\n</skill>\n",
        skill.name,
        skill.source.as_str(),
        skill.body
    );
    prompt.push_str(
        "When you finish, end your last message with a `<land-result outcome=\"landed|failed\" \
         target=… commit=… ci-status=…>` block on its own line. It goes back to the thread this \
         one came from. ",
    );
    match target {
        Some(branch) => {
            let _ = write!(
                prompt,
                "With a remote, the target is the repository's main branch, `{branch}`. "
            );
        }
        None => prompt.push_str(
            "With a remote, the target is the repository's main branch: the remote's default \
             branch, such as `main` or `master` (`git symbolic-ref refs/remotes/origin/HEAD` or \
             `git remote show origin`). ",
        ),
    }
    prompt.push_str(
        "Report `landed` only when the change is on the target (for a pull request, once it is \
         merged). Give the target, its commit if it uses Git, and the CI status. Report `failed` \
         when it did not get there, such as when CI failed, a conflict stopped the merge or the \
         pull request was refused, and say why before the block.",
    );
    prompt
}

/// Notifies the parent after the completed turn and its land result have been committed.
pub async fn turn_ended(inner: &Inner, thread: ThreadId, turn: TurnId) {
    match inner.db.run(move |db| db.land_result_parent(turn)).await {
        Ok(Some(parent)) => inner
            .events
            .send(InstanceEvent::ThreadChanged { thread: parent }),
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%thread, %error, "the land result could not be read");
        }
    }
}
