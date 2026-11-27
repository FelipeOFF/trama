//! The Merge button (#153, L06, L16, L23): the thread's changes land through a fork of kind `land`
//! that runs a land skill, as in the reference ("Opens a merge subthread for the current thread.").
//!
//! The land skills are the catalog's skills whose frontmatter has `metadata.trama-action: land`.
//! When the catalog has none, the skill Trama ships ([`BUILTIN_LAND_SKILL`]) runs, and the app also
//! offers "Create Merge Skill", a fork that proposes a skill for the project. The skill goes to the
//! fork's agent in the first prompt, as the reference's "The application has attached the following
//! agent skill", with the protocol of the `<land-result>` block.
//!
//! The land is done only when the change is on the target branch (L60): the skill reports
//! `landed` once the pull request is merged, with the target's commit, and `failed` otherwise.
//!
//! When a turn of a land thread ends, the last `<land-result>` block of its replies is kept on the
//! thread the fork came from, which shows it, and sets that thread's merge indicator (#143):
//! "Merged Changes" when it landed and "Failed to Merge Changes" when it failed. A turn without
//! the block leaves nothing.

use std::fmt::Write as _;

use trama_core::external::{ExternalBlock, ExternalContent, MessageKind};
use trama_core::{ContentBlock, LandReport, LandResult, Thread, ThreadId, TurnId};
use trama_db::ForkKind;
use trama_extensions::{Catalog, SkillAction, SkillSource, builtin_land_skill};

pub use trama_extensions::BUILTIN_LAND_SKILL;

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
    /// project and the plugins marked `trama-action: land`. Empty when only the built-in one runs.
    pub async fn merge_skills(&self, thread: ThreadId) -> Result<Vec<MergeSkill>, RuntimeError> {
        let catalog = self.merge_skill_catalog(thread).await?;
        Ok(catalog.land_skills().map(MergeSkill::from).collect())
    }

    async fn merge_skill_catalog(&self, thread: ThreadId) -> Result<Catalog, RuntimeError> {
        let place = self
            .inner
            .db
            .run(move |db| system_prompt::place(db, thread))
            .await?;
        let settings = self.inner.settings(place.workspace_root.as_deref())?;
        skills::load(&self.inner, &SkillSettings::read(&settings)?, place.roots()).await
    }

    /// Merge (the reference's `LandChanges`): forks the thread through its last finished turn
    /// into a land thread whose first turn runs the land skill `skill`, or the built-in one
    /// without a name. A name that is not a land skill of the thread's checkout refuses with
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
            None if catalog.land_skills().next().is_none() => builtin_land_skill(),
            None => return Err(RuntimeError::MergeSkillsChanged),
        };
        self.fork_with(thread, ForkKind::Land, land_prompt(&skill))
            .await
    }

    /// "Create Merge Skill": forks the thread into one whose first turn proposes a land skill for
    /// the project, with [`CREATE_MERGE_SKILL_PROMPT`].
    pub async fn create_merge_skill(&self, thread: ThreadId) -> Result<LandFork, RuntimeError> {
        self.fork_with(
            thread,
            ForkKind::Plain,
            CREATE_MERGE_SKILL_PROMPT.to_owned(),
        )
        .await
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
fn land_prompt(skill: &Skill) -> String {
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
         one came from. Report `landed` only when the change is on the target branch, merged into it \
         (for a pull request, once it is merged), and give the commit of the target that carries it. \
         Report `failed` when it did not get there, such as when CI failed, a conflict stopped the \
         merge or the pull request was refused, and say why before the block.",
    );
    prompt
}

/// At the end of a turn: when the thread is a land thread and the turn's replies end with a
/// `<land-result>` block, keeps it on the thread it came from and tells the readers that thread
/// changed. A failure stays in the log.
pub async fn turn_ended(inner: &Inner, thread: ThreadId, turn: TurnId) {
    let recorded = inner
        .db
        .run(move |db| {
            let mut replies = String::new();
            for message in db.land_replies(thread, turn)? {
                for block in &message.content {
                    append_reply(&mut replies, block);
                }
            }
            let Some(report) = LandReport::find(&replies) else {
                return Ok(None);
            };
            db.record_land_result(thread, turn, &report)
        })
        .await;
    match recorded {
        Ok(Some((parent, _))) => inner
            .events
            .send(InstanceEvent::ThreadChanged { thread: parent }),
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%thread, %error, "the land result could not be kept");
        }
    }
}

/// Adds the text of one block of the agent's reply.
fn append_reply(replies: &mut String, block: &ContentBlock) {
    match block {
        ContentBlock::Text { text } => {
            let _ = writeln!(replies, "{text}");
        }
        ContentBlock::External(ExternalBlock::Message(message))
            if message.kind == MessageKind::Agent =>
        {
            for content in &message.content {
                if let ExternalContent::Text { text } = content {
                    let _ = writeln!(replies, "{text}");
                }
            }
        }
        _ => {}
    }
}
