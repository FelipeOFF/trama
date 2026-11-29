//! The fork of a thread (L32, L39, #142): a new thread that starts with the transcript of another
//! through one of its messages and goes on from there. The thread it came from does not change.
//! Send to Fork sends a prompt to a new fork, and Start Review opens a fork whose first turn walks
//! through the changes of the thread ("Creates a fork that walks through the changes.").
//!
//! As in the reference ("This fork is isolated from its parent thread", "It starts with an isolated
//! copy of the parent thread"), the fork works in its own isolated checkout (L43): a copy of where
//! the thread works now, with what it has not committed, made by [`crate::isolation::fork_copy`].
//! A fork of a thread without a project (#155) works in a copy of the thread's folder.

use std::fs;
use std::io;
use std::path::Path;

use tokio::sync::mpsc;
use trama_core::{ContentBlock, MessageId, Thread, ThreadId};
use trama_db::{ForkKind, Isolation};

use crate::{InstanceEvent, Prompt, Runtime, RuntimeError, Sent, TurnEvent};

/// What the review fork asks the agent first.
pub const REVIEW_PROMPT: &str = "Walk through the changes made in this thread so far. Inspect \
the repository to see them as they are now, then present them in an order that is easy to \
follow: what each change does, why it is there and how the pieces connect. Point out anything \
that looks wrong, risky or unfinished. This is a review, not a request to change code: do not \
modify any files.";

/// The marker of a checkout, which the copy of a folder leaves out: the copy gets its own.
const MARKER: &str = ".trama/checkout.local.json";

impl Runtime {
    /// Forks the thread through the message `through`, inclusive, or through its last finished
    /// turn: a new thread with its title, in its own copy of the thread's checkout (L43), that
    /// shows below it and that the person counts as having seen. Nothing of the thread changes.
    ///
    /// Only the submitted conversation forks: a message of the turn under way refuses with
    /// [`trama_db::DbError::MessageNotForkable`], and without `through` that turn stays out. When
    /// the copy cannot be made, as with too little disk, the fork is not made either, and
    /// [`RuntimeError::ForkNotIsolated`] says why.
    pub async fn fork_thread(
        &self,
        thread: ThreadId,
        through: Option<MessageId>,
    ) -> Result<Thread, RuntimeError> {
        self.fork(thread, through, ForkKind::Plain).await
    }

    /// Send to Fork (L39): forks the thread through its last finished turn and sends the prompt
    /// to the fork. The fork stays when the prompt is refused.
    pub async fn send_to_fork(
        &self,
        thread: ThreadId,
        mut prompt: Prompt,
    ) -> Result<(Thread, Sent), RuntimeError> {
        let fork = self.fork(thread, None, ForkKind::Plain).await?;
        let targets: Vec<_> = prompt
            .content_mut()
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Comments(comments) => Some(&comments.groups),
                _ => None,
            })
            .flatten()
            .map(|group| group.message)
            .collect();
        if !targets.is_empty() {
            let fork_id = fork.id;
            let copied = self
                .inner
                .db
                .run(move |db| db.fork_comment_targets(thread, fork_id, &targets))
                .await?;
            trama_db::remap_comment_targets(prompt.content_mut(), &copied);
        }
        self.prompt_fork(fork, prompt).await
    }

    /// Start Review (L32): forks the thread through its last finished turn and opens in the fork
    /// a turn that walks through the changes, with [`REVIEW_PROMPT`].
    pub async fn start_review(&self, thread: ThreadId) -> Result<(Thread, Sent), RuntimeError> {
        if !self.can_start_review(thread).await? {
            return Err(RuntimeError::ReviewUnavailable { thread });
        }
        let fork = self.fork(thread, None, ForkKind::Review).await?;
        self.prompt_fork(fork, Prompt::text(REVIEW_PROMPT)).await
    }

    pub(crate) async fn prompt_fork(
        &self,
        fork: Thread,
        prompt: Prompt,
    ) -> Result<(Thread, Sent), RuntimeError> {
        self.prompt_fork_with_retry(fork, prompt, None).await
    }

    pub(crate) async fn prompt_fork_with_retry(
        &self,
        fork: Thread,
        prompt: Prompt,
        retry_text: Option<&str>,
    ) -> Result<(Thread, Sent), RuntimeError> {
        let sent = self
            .prompt_thread(fork.id, prompt)
            .await
            .map_err(|source| RuntimeError::ForkPrompt {
                fork: fork.id,
                source: Box::new(source),
                retry_text: retry_text.map(str::to_owned),
            })?;
        Ok((fork, sent))
    }

    /// Whether "Start Review" is offered on the thread (L48), as the reference's
    /// `can_start_review_or_land`: on a top-level thread and on a plain fork, and not on a
    /// review, a merge thread or a subagent's thread.
    pub async fn can_start_review(&self, thread: ThreadId) -> Result<bool, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                if db.subagent_parent(thread)?.is_some() {
                    return Ok(false);
                }
                Ok(matches!(
                    db.fork_origin(thread)?,
                    None | Some((_, ForkKind::Plain))
                ))
            })
            .await
    }

    /// The thread the fork came from, if the thread is a fork.
    pub async fn fork_parent(&self, thread: ThreadId) -> Result<Option<ThreadId>, RuntimeError> {
        self.inner.db.run(move |db| db.fork_parent(thread)).await
    }

    pub(crate) async fn fork(
        &self,
        thread: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
    ) -> Result<Thread, RuntimeError> {
        let without_project = self
            .inner
            .db
            .run(move |db| db.is_without_project(db.thread(thread)?.workspace_id))
            .await?;
        let fork = if without_project {
            self.fork_folder(thread, through, kind).await?
        } else {
            let inner = self.inner.clone();
            let (fork, source) = self
                .inner
                .db
                .run(move |db| {
                    let root = db.workspace_root(db.thread(thread)?.workspace_id)?;
                    let automatic = crate::compaction::automatic_default(&inner, root.as_deref());
                    db.stage_fork_with_default(thread, through, kind, automatic)
                })
                .await?;
            self.isolate_fork(thread, fork, source).await?
        };
        crate::inbox::notify(
            &self.inner,
            InstanceEvent::ThreadCreated {
                thread: fork.id,
                workspace: fork.workspace_id,
            },
        )
        .await;
        Ok(fork)
    }

    /// Gives the new fork its copy of the checkout and returns it as it works there; a fork whose
    /// copy could not be made is deleted, as it was never shown.
    async fn isolate_fork(
        &self,
        thread: ThreadId,
        fork: Thread,
        source: Option<Isolation>,
    ) -> Result<Thread, RuntimeError> {
        let (instance, forked) = (self.inner.instance.clone(), fork.id);
        if let Err(error) =
            tokio::task::spawn_blocking(move || crate::assets::copy(&instance, thread, forked))
                .await
                .map_err(io::Error::other)
                .and_then(|copied| copied)
        {
            self.discard_unpublished_fork(forked).await;
            return Err(RuntimeError::ForkNotIsolated {
                thread,
                reason: error.to_string(),
            });
        }
        let (events, mut notices) = mpsc::unbounded_channel();
        let made = crate::isolation::fork_copy(&self.inner, &fork, source, &events).await;
        let fork = fork.id;
        drop(events);
        let mut shown = Vec::new();
        while let Some(event) = notices.recv().await {
            match event {
                TurnEvent::IsolationNotice { notice } => shown.push(notice),
                TurnEvent::Hook(notice) => shown.push(notice.text),
                _ => {}
            }
        }
        let refused = match made {
            Ok(Some(_)) => {
                for notice in &shown {
                    tracing::info!(%fork, notice, "fork checkout");
                }
                return self.inner.db.run(move |db| db.thread(fork)).await;
            }
            Ok(None) => RuntimeError::ForkNotIsolated {
                thread,
                reason: shown.join("; "),
            },
            Err(error) => error,
        };
        self.discard_unpublished_fork(fork).await;
        Err(refused)
    }

    async fn discard_unpublished_fork(&self, fork: ThreadId) {
        if let Err(error) = self.inner.db.run(move |db| db.delete_thread(fork)).await {
            tracing::warn!(%fork, %error, "a fork without its checkout stayed in the database");
        } else {
            remove_folder(&self.inner.instance.thread_files(fork));
        }
    }

    /// Forks a thread without a project into a copy of its folder, `threads/<fork>` (L43).
    async fn fork_folder(
        &self,
        thread: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
    ) -> Result<Thread, RuntimeError> {
        let (origin, origin_version) = self
            .inner
            .db
            .run(move |db| {
                let origin = db.thread(thread)?;
                Ok((
                    db.checkout(origin.checkout_id)?.root,
                    origin.mutation_version,
                ))
            })
            .await?;
        let fork = ThreadId::new();
        let root = self.inner.instance.threads().join(fork.to_string());
        let target = root.clone();
        let instance = self.inner.instance.clone();
        let files = instance.thread_files(fork);
        let clean = |_: &RuntimeError| {
            remove_folder(&root);
            remove_folder(&files);
        };
        tokio::task::spawn_blocking(move || {
            copy_folder(&origin, &target)?;
            crate::assets::copy(&instance, thread, fork)
        })
        .await
        .map_err(io::Error::other)
        .and_then(|copied| copied)
        .map_err(|source| RuntimeError::ForkNotIsolated {
            thread,
            reason: source.to_string(),
        })
        .inspect_err(clean)?;
        let made = root.clone();
        let inner = self.inner.clone();
        self.inner
            .db
            .run(move |db| {
                let automatic = crate::compaction::automatic_default(&inner, Some(&made));
                db.fork_thread_without_project(
                    fork,
                    thread,
                    through,
                    kind,
                    (&made, origin_version),
                    automatic,
                )
            })
            .await
            .inspect_err(clean)
    }
}

/// Copies the folder of a thread without a project, which has no git, as it is: every file, the
/// hidden ones too, and the symbolic links as links, without the checkout marker.
fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to.parent().unwrap_or(to))?;
    fs::create_dir(to)?;
    copy_tree(from, to, from)
}

fn copy_tree(dir: &Path, to: &Path, root: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .strip_prefix(root)
            .is_ok_and(|relative| relative == Path::new(MARKER))
        {
            continue;
        }
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&path)?, &target)?;
        } else if kind.is_dir() {
            fs::create_dir(&target)?;
            copy_tree(&path, &target, root)?;
        } else {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// Removes the copy of a fork that was not made.
fn remove_folder(root: &Path) {
    if let Err(error) = fs::remove_dir_all(root)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %root.display(), "the folder of a fork not made stayed");
    }
}
