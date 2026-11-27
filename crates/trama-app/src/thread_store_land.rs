//! The Merge button of the open thread (#153, L06): the land skills it can run, the land thread it
//! opens, "Create Merge Skill", and the results of the land threads in the transcript.

use gpui::Context;
use trama_core::{LandResult, Timestamp};
use trama_runtime::{MergeSkill, RuntimeError};

use super::{Forked, ThreadStore, flatten};
use crate::transcript::Piece;

/// What the Merge button knows of the thread's land skills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeSkills {
    /// Not searched yet.
    Unknown,
    /// "Finding Merge Skills…": the search is under way.
    Finding,
    /// The land skills of the checkout; none means the built-in one runs.
    Found(Vec<MergeSkill>),
    /// The search failed, with why.
    Failed(String),
}

impl ThreadStore {
    /// The land skills the Merge button offers.
    pub const fn merge_skills(&self) -> &MergeSkills {
        &self.merge_skills
    }

    /// Searches the thread's land skills again, as the reference does whenever the menu opens.
    pub fn find_merge_skills(&mut self, cx: &mut Context<Self>) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let found = self
            .host
            .spawn(async move { runtime.merge_skills(thread).await });
        if !matches!(self.merge_skills, MergeSkills::Found(_)) {
            self.merge_skills = MergeSkills::Finding;
        }
        self.finding_merge_skills = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                this.merge_skills = match flatten(found) {
                    Ok(skills) => MergeSkills::Found(skills),
                    Err(error) => {
                        tracing::warn!(thread = %this.thread, %error, "merge skills not found");
                        MergeSkills::Failed(error)
                    }
                };
                this.finding_merge_skills = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Merge: opens a land thread that runs the land skill `skill`, or the built-in one.
    pub fn land(&mut self, skill: Option<String>, cx: &mut Context<Self>) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let made = self.host.spawn(async move {
            let landed = runtime.land(thread, skill).await?;
            Ok::<_, RuntimeError>(Forked {
                thread: landed.thread.id,
                turn: landed.sent.started().map(|handle| (handle, landed.prompt)),
                failure: None,
            })
        });
        self.await_fork(made, None, String::new(), cx);
    }

    /// "Create Merge Skill": opens a fork that proposes a land skill for the project.
    pub fn create_merge_skill(&mut self, cx: &mut Context<Self>) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let made = self.host.spawn(async move {
            let created = runtime.create_merge_skill(thread).await?;
            Ok::<_, RuntimeError>(Forked {
                thread: created.thread.id,
                turn: created
                    .sent
                    .started()
                    .map(|handle| (handle, created.prompt)),
                failure: None,
            })
        });
        self.await_fork(
            made,
            None,
            trama_runtime::CREATE_MERGE_SKILL_PROMPT.to_owned(),
            cx,
        );
    }

    /// The results of the thread's land threads, the oldest first.
    pub fn land_results(&self) -> &[LandResult] {
        &self.lands
    }
}

/// The turns, each with when it started (none for a live turn not yet recorded), with the land
/// results placed among them by when they came.
pub(super) fn with_lands(
    turns: Vec<(Option<Timestamp>, Vec<Piece>)>,
    lands: &[LandResult],
) -> Vec<Vec<Piece>> {
    let mut lands = lands.iter().peekable();
    let mut placed = Vec::with_capacity(turns.len() + lands.len());
    for (started, pieces) in turns {
        while let Some(land) = lands.next_if(|land| started.is_some_and(|at| land.at < at)) {
            placed.push(vec![Piece::Land(land.report.clone())]);
        }
        placed.push(pieces);
    }
    placed.extend(lands.map(|land| vec![Piece::Land(land.report.clone())]));
    placed
}
