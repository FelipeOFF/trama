//! The comment the person writes on an excerpt and has not sent (#177, L87): the store keeps it
//! with the thread as she writes, and hands it back to the view when the thread opens again, as
//! the reference keeps pending comments in its `CommentSet`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::Context;
use tokio::sync::mpsc;
use trama_core::{CommentGroup, ThreadId};

use super::{ThreadStore, flatten};
use crate::host::Host;

/// Where the store keeps the unsent comment.
pub(super) struct CommentDraft {
    /// The comments to keep, written in order by one task, the newest of those waiting only.
    saves: mpsc::UnboundedSender<(u64, Option<CommentGroup>)>,
    saved: Arc<AtomicU64>,
    revision: u64,
    current: Option<CommentGroup>,
    sending: Option<u64>,
    /// The comment kept from before, until the transcript can place it.
    restored: Option<CommentGroup>,
}

impl CommentDraft {
    pub(super) fn new(host: &Arc<Host>, thread: ThreadId) -> Self {
        let (saves, mut queued) = mpsc::unbounded_channel::<(u64, Option<CommentGroup>)>();
        let saved = Arc::new(AtomicU64::new(0));
        let written = Arc::clone(&saved);
        let runtime = host.runtime().clone();
        drop(host.spawn(async move {
            while let Some(mut next) = queued.recv().await {
                while let Ok(newer) = queued.try_recv() {
                    next = newer;
                }
                let (revision, draft) = next;
                match runtime.set_comment_draft(thread, draft).await {
                    Ok(()) => written.store(revision, Ordering::Release),
                    Err(error) => {
                        tracing::warn!(%thread, %error, "the unsent comment could not be kept");
                    }
                }
            }
        }));
        Self {
            saves,
            saved,
            revision: 0,
            current: None,
            sending: None,
            restored: None,
        }
    }
}

impl ThreadStore {
    /// Reads the comment the thread kept, for the view to open it again.
    pub(super) fn load_comment_draft(&self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let read = self
            .host
            .spawn(async move { runtime.comment_draft(thread).await });
        cx.spawn(async move |this, cx| {
            let read = flatten(read.await);
            this.update(cx, |this, cx| match read {
                Ok(draft) if this.comment_draft.revision == 0 => {
                    this.comment_draft.current.clone_from(&draft);
                    this.comment_draft.restored = draft;
                    this.offer_comment_draft();
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%thread, %error, "the unsent comment could not be read");
                }
            })
            .ok();
        })
        .detach();
    }

    /// Hands the kept comment to the view, as a comment to open again, once the transcript that
    /// holds its excerpt is loaded.
    pub(super) fn offer_comment_draft(&mut self) {
        if self.loaded
            && let Some(draft) = self.comment_draft.restored.take()
        {
            self.rejected_comments.push_back(draft);
        }
    }

    /// Keeps the comment being written, its group with the text as the last entry of the chain;
    /// `None` drops it, once it is sent, cancelled or turned into a note.
    pub fn keep_comment_draft(&mut self, draft: Option<CommentGroup>) {
        let state = &mut self.comment_draft;
        if state.revision != 0 && state.sending != Some(state.revision) && state.current == draft {
            return;
        }
        state.revision += 1;
        state.restored = None;
        state.current.clone_from(&draft);
        let _ = state.saves.send((state.revision, draft));
    }

    pub(crate) fn comment_draft_is_busy(&self) -> bool {
        let draft = &self.comment_draft;
        draft.sending.is_some() || draft.saved.load(Ordering::Acquire) != draft.revision
    }

    /// A new view of a surviving store can use the in-memory draft, including unsaved edits.
    pub(crate) fn reopen_comment_draft(&mut self, cx: &mut Context<Self>) {
        let draft = &mut self.comment_draft;
        if draft.sending != Some(draft.revision) && self.rejected_comments.is_empty() {
            draft.restored.clone_from(&draft.current);
            self.offer_comment_draft();
            cx.notify();
        }
    }

    pub(super) const fn begin_comment_delivery(&mut self) -> u64 {
        let draft = &mut self.comment_draft;
        draft.sending = Some(draft.revision);
        draft.revision
    }

    pub(super) fn finish_comment_delivery(&mut self, revision: u64, delivered: bool) {
        let draft = &mut self.comment_draft;
        if draft.sending == Some(revision) {
            draft.sending = None;
        }
        if delivered && draft.revision == revision {
            self.keep_comment_draft(None);
        }
    }
}
