//! The comment the person writes on an excerpt and has not sent (#177, L87): the store keeps it
//! with the thread as she writes, and hands it back to the view when the thread opens again, as
//! the reference keeps pending comments in its `CommentSet`.

use std::sync::Arc;

use gpui::Context;
use tokio::sync::mpsc;
use trama_core::{CommentGroup, ThreadId};

use super::{ThreadStore, flatten};
use crate::host::Host;

/// Where the store keeps the unsent comment.
pub(super) struct CommentDraft {
    /// The comments to keep, written in order by one task, the newest of those waiting only.
    saves: mpsc::UnboundedSender<Option<CommentGroup>>,
    /// The comment kept from before, until the transcript can place it.
    restored: Option<CommentGroup>,
    /// Whether the person wrote or dropped a comment since the store opened, which the kept one
    /// no longer replaces.
    touched: bool,
}

impl CommentDraft {
    pub(super) fn new(host: &Arc<Host>, thread: ThreadId) -> Self {
        let (saves, mut queued) = mpsc::unbounded_channel::<Option<CommentGroup>>();
        let runtime = host.runtime().clone();
        drop(host.spawn(async move {
            while let Some(mut draft) = queued.recv().await {
                while let Ok(newer) = queued.try_recv() {
                    draft = newer;
                }
                if let Err(error) = runtime.set_comment_draft(thread, draft).await {
                    tracing::warn!(%thread, %error, "the unsent comment could not be kept");
                }
            }
        }));
        Self {
            saves,
            restored: None,
            touched: false,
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
                Ok(draft) if !this.comment_draft.touched => {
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
        self.comment_draft.touched = true;
        self.comment_draft.restored = None;
        let _ = self.comment_draft.saves.send(draft);
    }
}
