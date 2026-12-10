//! The changes of a thread (#206, L149), shared by the Changes panel and the diff tab.
//!
//! As the reference's `ThreadDiff`, they hold the comparison base the person chose, the project filter, and the
//! diff the runtime made against that base.
//!
//! A thread starts with the base of the setting `file_pane.default_diff_base`. While a panel or a
//! tab shows the changes, they are read again every [`REFRESH_INTERVAL`], so they follow the
//! disk, and after each turn of the thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, EventEmitter, Task};
use serde::{Deserialize, Serialize};
use trama_core::{CheckoutId, ThreadId};
use trama_runtime::{
    DiffBase, DiffError, FileDiff, ProjectDiff, Settings, SettingsScope, ThreadDiff,
};

use crate::host::Host;

/// How often the changes are read again while they show.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
/// The setting with the base a thread starts with.
pub const DEFAULT_DIFF_BASE_KEY: &str = "file_pane.default_diff_base";

/// The texts of the reference.
pub const NO_CHANGES: &str = "No changes";
pub const DIFF_UNREADABLE: &str = "Diff contents could not be loaded";
pub const RESOLVING_BASE: &str = "Resolving comparison base";
pub const NO_DEFAULT_BRANCH: &str = "Couldn't find the default comparison branch";
pub const NO_COMMON_ANCESTOR: &str = "HEAD and comparison branch have no common ancestor";
pub const BASE_UNRESOLVED: &str = "Couldn't resolve comparison base";
pub const COMPARISON_UNAVAILABLE: &str = "Comparison unavailable with this checkout";
pub const SHALLOW_HISTORY: &str = "Comparison unavailable with this checkout's history";

/// The values of `file_pane.default_diff_base`, as the reference's `default_diff_base`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultDiffBase {
    #[default]
    Branch,
    Uncommitted,
    LastTurn,
}

impl DefaultDiffBase {
    /// The setting from the instance's settings file; the default one when the file does not
    /// hold valid settings, with a warning in the log.
    pub fn load(file: &Path) -> Self {
        let read = Settings::load([(SettingsScope::Instance, file)])
            .and_then(|settings| settings.get::<Self>(DEFAULT_DIFF_BASE_KEY));
        match read {
            Ok(base) => base.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "the default diff base could not be read; using Branch");
                Self::default()
            }
        }
    }

    pub const fn base(self) -> DiffBase {
        match self {
            Self::Branch => DiffBase::default_branch(),
            Self::Uncommitted => DiffBase::LastCommit,
            Self::LastTurn => DiffBase::LastTurn,
        }
    }
}

/// The text of a base error, as the reference's.
pub const fn error_text(error: &DiffError) -> &'static str {
    match error {
        DiffError::Unavailable => COMPARISON_UNAVAILABLE,
        DiffError::NoDefaultBranch(_) => NO_DEFAULT_BRANCH,
        DiffError::NoCommonAncestor => NO_COMMON_ANCESTOR,
        DiffError::ShallowHistory => SHALLOW_HISTORY,
        DiffError::Unresolved(_) | DiffError::NoLastTurn(_) => BASE_UNRESOLVED,
        DiffError::Unreadable(_) => DIFF_UNREADABLE,
    }
}

/// The detail under "Couldn't resolve comparison base" without a Last Turn base, as the
/// reference's errors of `last_turn_base_version`.
pub const NO_ASSISTANT_TURN: &str = "the thread has no assistant turn";
pub const WORKTREE_NOT_RECORDED: &str = "the worktree was not recorded for this comparison";

/// The detail under "Couldn't find the default comparison branch" and under "Couldn't resolve
/// comparison base" for Last Turn, as the reference's.
pub fn error_detail(error: &DiffError) -> Option<String> {
    use trama_runtime::{LastTurnMissing, NoDefaultBranch};
    let why = match error {
        DiffError::NoDefaultBranch(why) => why,
        DiffError::NoLastTurn(LastTurnMissing::NoTurn) => {
            return Some(NO_ASSISTANT_TURN.to_owned());
        }
        DiffError::NoLastTurn(LastTurnMissing::NotRecorded) => {
            return Some(WORKTREE_NOT_RECORDED.to_owned());
        }
        _ => return None,
    };
    Some(match why {
        NoDefaultBranch::RemoteWithoutHead(remote) => format!(
            "No default comparison branch. Run `git remote set-head {remote} --auto` to set one."
        ),
        NoDefaultBranch::Unset => {
            "No default comparison branch. Add a Git remote or set `init.defaultBranch`.".to_owned()
        }
        NoDefaultBranch::NotInCheckout(branch) => {
            format!("The default comparison branch {branch} is not in this checkout.")
        }
    })
}

/// What the changes are now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loaded {
    /// Before the first read of this base.
    Resolving,
    Ready(Arc<ThreadDiff>),
    /// The runtime could not make the diff.
    Failed(String),
}

type Revisions = HashMap<(CheckoutId, PathBuf), String>;

fn revisions(loaded: &Loaded) -> Revisions {
    let Loaded::Ready(diff) = loaded else {
        return Revisions::new();
    };
    diff.projects
        .iter()
        .filter_map(|project| Some((project.checkout, project.changes.as_ref().ok()?)))
        .flat_map(|(checkout, files)| {
            files
                .iter()
                .map(move |file| ((checkout, file.path.clone()), file.revision()))
        })
        .collect()
}

/// What the changes tell their readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadChangesEvent {
    /// The diff was read again and is different.
    Changed,
}

/// The thread's changes.
pub struct ThreadChanges {
    thread: ThreadId,
    host: Arc<Host>,
    base: DiffBase,
    base_version: u64,
    /// The project the diff shows; none for "All Projects".
    filter: Option<CheckoutId>,
    loaded: Loaded,
    reading: Option<Task<()>>,
    /// Whether a read is due after the one under way.
    stale: bool,
    /// How many readers show the changes; while some do, they follow the disk.
    showing: usize,
    refresh: Option<Task<()>>,
    /// The files marked as seen (#207), with the revision each mark holds for, once read.
    seen: Option<HashMap<(CheckoutId, PathBuf), String>>,
    /// The revision of each file of the diff, as [`FileDiff::revision`].
    revisions: Arc<Revisions>,
    reading_seen: Option<Task<()>>,
}

impl std::fmt::Debug for ThreadChanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadChanges")
            .field("thread", &self.thread)
            .field("base", &self.base)
            .field("filter", &self.filter)
            .field("loaded", &self.loaded)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<ThreadChangesEvent> for ThreadChanges {}

impl ThreadChanges {
    pub fn new(thread: ThreadId, host: Arc<Host>, base: DiffBase) -> Self {
        Self {
            thread,
            host,
            base,
            base_version: 0,
            filter: None,
            loaded: Loaded::Resolving,
            reading: None,
            stale: false,
            showing: 0,
            refresh: None,
            seen: None,
            revisions: Arc::default(),
            reading_seen: None,
        }
    }

    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    pub const fn host(&self) -> &Arc<Host> {
        &self.host
    }

    /// The comparison base.
    pub const fn base(&self) -> &DiffBase {
        &self.base
    }

    pub const fn loaded(&self) -> &Loaded {
        &self.loaded
    }

    /// The diff, once read.
    pub const fn diff(&self) -> Option<&Arc<ThreadDiff>> {
        match &self.loaded {
            Loaded::Ready(diff) => Some(diff),
            Loaded::Resolving | Loaded::Failed(_) => None,
        }
    }

    /// The project the filter shows; none for "All Projects".
    pub const fn filter(&self) -> Option<CheckoutId> {
        self.filter
    }

    /// The projects the filter lets through.
    pub fn projects(&self) -> Vec<&ProjectDiff> {
        self.diff().map_or_else(Vec::new, |diff| {
            diff.projects
                .iter()
                .filter(|project| self.filter.is_none_or(|only| only == project.checkout))
                .collect()
        })
    }

    /// The error of the only project shown, when its diff could not be made.
    pub fn only_error(&self) -> Option<&DiffError> {
        match self.projects().as_slice() {
            [only] => only.changes.as_ref().err(),
            _ => None,
        }
    }

    /// The branch the diff compares with, for "Since <branch>": the first shown project's.
    pub fn branch_label(&self) -> Option<String> {
        self.projects()
            .iter()
            .find_map(|project| project.branch.clone())
    }

    /// Whether the thread has more than one project, so the filter shows.
    pub fn has_projects(&self) -> bool {
        self.diff().is_some_and(|diff| diff.projects.len() > 1)
    }

    /// Whether the shown projects have a changed file.
    pub fn has_changes(&self) -> bool {
        self.projects().iter().any(|project| {
            project
                .changes
                .as_ref()
                .is_ok_and(|files| !files.is_empty())
        })
    }

    /// Whether the person marked the file as seen at its revision now.
    pub fn is_seen(&self, checkout: CheckoutId, path: &Path) -> bool {
        let key = (checkout, path.to_path_buf());
        self.seen
            .as_ref()
            .and_then(|seen| seen.get(&key))
            .is_some_and(|revision| self.revisions.get(&key) == Some(revision))
    }

    /// The files of the shown projects marked as seen, and how many files they have, for the
    /// reference's `diff-seen-progress`.
    pub fn seen_progress(&self) -> (usize, usize) {
        let files: Vec<(CheckoutId, &FileDiff)> = self
            .projects()
            .into_iter()
            .filter_map(|project| Some((project.checkout, project.changes.as_ref().ok()?)))
            .flat_map(|(checkout, files)| files.iter().map(move |file| (checkout, file)))
            .collect();
        let seen = files
            .iter()
            .filter(|(checkout, file)| self.is_seen(*checkout, &file.path))
            .count();
        (seen, files.len())
    }

    /// Marks the files as seen at their revisions now, or as unseen, and keeps the marks.
    pub fn set_seen(
        &mut self,
        files: &[(CheckoutId, PathBuf)],
        seen: bool,
        cx: &mut Context<Self>,
    ) {
        let marks: Vec<(CheckoutId, PathBuf, Option<String>)> = files
            .iter()
            .filter_map(|key| {
                let revision = self.revisions.get(key)?;
                Some((key.0, key.1.clone(), seen.then(|| revision.clone())))
            })
            .collect();
        let known = self.seen.get_or_insert_default();
        for (checkout, path, revision) in &marks {
            match revision {
                Some(revision) => known.insert((*checkout, path.clone()), revision.clone()),
                None => known.remove(&(*checkout, path.clone())),
            };
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let kept = self
            .host
            .spawn(async move { runtime.set_seen_files(thread, marks).await });
        cx.background_executor()
            .spawn(async move {
                if let Ok(Err(error)) = kept.await {
                    tracing::warn!(%thread, %error, "the seen files could not be kept");
                }
            })
            .detach();
        cx.emit(ThreadChangesEvent::Changed);
        cx.notify();
    }

    /// Reads the marks the thread kept, once.
    fn read_seen(&mut self, cx: &Context<Self>) {
        if self.seen.is_some() || self.reading_seen.is_some() {
            return;
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let read = self
            .host
            .spawn(async move { runtime.seen_files(thread).await });
        self.reading_seen = Some(cx.spawn(async move |this, cx| {
            let found = match read.await {
                Ok(Ok(found)) => found,
                Ok(Err(error)) => {
                    tracing::warn!(%thread, %error, "the seen files could not be read");
                    Vec::new()
                }
                Err(error) => {
                    tracing::warn!(%thread, %error, "the seen files could not be read");
                    Vec::new()
                }
            };
            this.update(cx, |this, cx| {
                this.reading_seen = None;
                let known = this.seen.get_or_insert_default();
                for file in found {
                    // A mark made while the read was under way is newer.
                    known
                        .entry((file.checkout, file.path))
                        .or_insert(file.revision);
                }
                cx.emit(ThreadChangesEvent::Changed);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Compares with another base: the diff is read again.
    pub fn set_base(&mut self, base: DiffBase, cx: &mut Context<Self>) {
        if self.base == base {
            return;
        }
        self.base = base;
        self.base_version = self.base_version.wrapping_add(1);
        self.loaded = Loaded::Resolving;
        cx.emit(ThreadChangesEvent::Changed);
        cx.notify();
        self.reload(cx);
    }

    /// Shows only the project, or every one.
    pub fn set_filter(&mut self, filter: Option<CheckoutId>, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            cx.emit(ThreadChangesEvent::Changed);
            cx.notify();
        }
    }

    /// A reader starts or stops showing the changes. While one shows them, they are read again
    /// every [`REFRESH_INTERVAL`].
    pub fn set_showing(&mut self, showing: bool, cx: &mut Context<Self>) {
        if showing {
            self.showing += 1;
            if self.showing == 1 {
                self.read_seen(cx);
                self.reload(cx);
                self.start_refresh(cx);
            }
        } else {
            self.showing = self.showing.saturating_sub(1);
            if self.showing == 0 {
                self.refresh = None;
                self.stale = false;
            }
        }
    }

    pub const fn is_showing(&self) -> bool {
        self.showing > 0
    }

    /// Reads the diff again, after the read under way if there is one.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.is_showing() {
            return;
        }
        if self.reading.is_some() {
            self.stale = true;
            return;
        }
        let runtime = self.host.runtime().clone();
        let (thread, base) = (self.thread, self.base.clone());
        let read = self
            .host
            .spawn(async move { runtime.thread_diff(thread, &base).await });
        let asked = self.base_version;
        let previous = self.loaded.clone();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let loaded = match read.await {
                Ok(Ok(diff)) => Loaded::Ready(Arc::new(diff)),
                Ok(Err(error)) => Loaded::Failed(error.to_string()),
                Err(error) => Loaded::Failed(error.to_string()),
            };
            let changed = cx
                .background_executor()
                .spawn(async move {
                    (previous != loaded).then(|| {
                        let revisions = revisions(&loaded);
                        (loaded, revisions)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.reading = None;
                if this.base_version == asked
                    && let Some((loaded, revisions)) = changed
                {
                    this.revisions = Arc::new(revisions);
                    this.apply(loaded, cx);
                }
                if std::mem::take(&mut this.stale) {
                    this.reload(cx);
                }
            })
            .ok();
        }));
    }

    fn apply(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        if let Loaded::Failed(error) = &loaded {
            tracing::warn!(thread = %self.thread, %error, "the thread's changes could not be read");
        }
        self.loaded = loaded;
        if let Some(only) = self.filter
            && self
                .diff()
                .is_some_and(|diff| diff.projects.iter().all(|project| project.checkout != only))
        {
            self.filter = None;
        }
        cx.emit(ThreadChangesEvent::Changed);
        cx.notify();
    }

    fn start_refresh(&mut self, cx: &Context<Self>) {
        self.refresh = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                if this
                    .update(cx, |this, cx| {
                        if this.reading.is_none() {
                            this.reload(cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use trama_runtime::LastTurnMissing;

    use super::*;

    #[test]
    fn without_a_last_turn_base_the_text_and_detail_are_the_references() {
        let none = DiffError::NoLastTurn(LastTurnMissing::NoTurn);
        let unrecorded = DiffError::NoLastTurn(LastTurnMissing::NotRecorded);
        assert_eq!(error_text(&none), "Couldn't resolve comparison base");
        assert_eq!(error_text(&unrecorded), "Couldn't resolve comparison base");
        assert_eq!(
            error_detail(&none).as_deref(),
            Some("the thread has no assistant turn")
        );
        assert_eq!(
            error_detail(&unrecorded).as_deref(),
            Some("the worktree was not recorded for this comparison")
        );
        assert_eq!(error_detail(&DiffError::NoCommonAncestor), None);
        assert_eq!(DefaultDiffBase::LastTurn.base(), DiffBase::LastTurn);
    }
}
