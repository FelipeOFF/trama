//! The comments the person writes on excerpts and has not sent (#177, L87; #196): the store keeps
//! them with the thread as she writes, and hands them back to the view when the thread opens
//! again, as the reference keeps its pending comments in its `CommentSet`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::Context;
use tokio::sync::mpsc;
use trama_core::{CommentGroup, ContentBlock, ThreadId, TurnId};

use super::{ThreadStore, flatten};
use crate::host::Host;

/// Where the store keeps the unsent comments.
pub(super) struct CommentDraft {
    /// The lists to keep, written in order by one task, the newest of those waiting only.
    saves: mpsc::UnboundedSender<(u64, Vec<CommentGroup>)>,
    saved: Arc<AtomicU64>,
    revision: u64,
    current: Vec<CommentGroup>,
    sending: Option<u64>,
    /// The comments kept from before, until the transcript can place them.
    restored: Vec<CommentGroup>,
}

impl CommentDraft {
    pub(super) fn new(host: &Arc<Host>, thread: ThreadId) -> Self {
        let (saves, mut queued) = mpsc::unbounded_channel::<(u64, Vec<CommentGroup>)>();
        let saved = Arc::new(AtomicU64::new(0));
        let written = Arc::clone(&saved);
        let runtime = host.runtime().clone();
        drop(host.spawn(async move {
            while let Some(mut next) = queued.recv().await {
                while let Ok(newer) = queued.try_recv() {
                    next = newer;
                }
                let (revision, pending) = next;
                match runtime.set_pending_comments(thread, pending).await {
                    Ok(()) => written.store(revision, Ordering::Release),
                    Err(error) => {
                        tracing::warn!(%thread, %error, "the unsent comments could not be kept");
                    }
                }
            }
        }));
        Self {
            saves,
            saved,
            revision: 0,
            current: Vec::new(),
            sending: None,
            restored: Vec::new(),
        }
    }
}

/// The turn the store sent and follows, with the draft's text, so that interrupting it before
/// the agent answers gives the text back (#196).
pub(super) struct SentTurn {
    pub(super) turn: TurnId,
    pub(super) text: String,
    pub(super) interrupted: bool,
}

impl ThreadStore {
    /// Reads the comments the thread kept, for the view to open them again.
    pub(super) fn load_comment_draft(&self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let read = self
            .host
            .spawn(async move { runtime.pending_comments(thread).await });
        cx.spawn(async move |this, cx| {
            let read = flatten(read.await);
            this.update(cx, |this, cx| match read {
                Ok(pending) if this.comment_draft.revision == 0 => {
                    this.comment_draft.current.clone_from(&pending);
                    this.comment_draft.restored = pending;
                    this.offer_comment_draft();
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%thread, %error, "the unsent comments could not be read");
                }
            })
            .ok();
        })
        .detach();
    }

    /// Hands the kept comments to the view, as comments to open again, once the transcript that
    /// holds their excerpts is loaded.
    pub(super) fn offer_comment_draft(&mut self) {
        if self.loaded {
            let restored = std::mem::take(&mut self.comment_draft.restored);
            self.rejected_comments.extend(restored);
        }
    }

    /// Keeps the comments being written, each group with its text as the last entry of the
    /// chain; an empty list drops them, once they are sent, cancelled or turned into notes.
    pub fn keep_comment_draft(&mut self, pending: Vec<CommentGroup>) {
        let state = &mut self.comment_draft;
        if state.revision != 0 && state.sending != Some(state.revision) && state.current == pending
        {
            return;
        }
        state.revision += 1;
        state.restored.clear();
        state.current.clone_from(&pending);
        let _ = state.saves.send((state.revision, pending));
    }

    pub(crate) fn comment_draft_is_busy(&self) -> bool {
        let draft = &self.comment_draft;
        draft.sending.is_some() || draft.saved.load(Ordering::Acquire) != draft.revision
    }

    /// A new view of a surviving store can use the in-memory comments, including unsaved edits.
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
            self.keep_comment_draft(Vec::new());
        }
    }

    /// Takes back the turn the person interrupted before the agent answered (#196): its text
    /// goes back to the draft and its comments back to the pending ones, as the reference's
    /// `restore_comments_delivered_with_message`.
    pub(super) fn withdraw_interrupted(&mut self, cx: &Context<Self>) {
        let Some(sent) = self.sent_turn.take().filter(|sent| sent.interrupted) else {
            return;
        };
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let turn = sent.turn;
        let withdrawn = self
            .host
            .spawn(async move { runtime.withdraw_unanswered_turn(thread, turn).await });
        cx.spawn(async move |this, cx| {
            let withdrawn = flatten(withdrawn.await);
            this.update(cx, |this, cx| match withdrawn {
                Ok(Some(content)) => {
                    let (text, groups) = prompt_parts(&content);
                    let text = if sent.text.is_empty() {
                        text
                    } else {
                        sent.text
                    };
                    if !text.is_empty() {
                        this.rejected.push(text);
                    }
                    this.rejected_comments.extend(groups);
                    // The turn is gone from the thread, so no snapshot will hold it.
                    this.live.retain(|live| live.turn != turn);
                    this.reload(cx);
                    cx.notify();
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%thread, %error, "the interrupted turn could not be taken back");
                }
            })
            .ok();
        })
        .detach();
    }
}

/// The text and the comment groups of a prompt's content.
fn prompt_parts(content: &[ContentBlock]) -> (String, Vec<CommentGroup>) {
    let mut texts = Vec::new();
    let mut groups = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } => texts.push(text.as_str()),
            ContentBlock::Comments(comments) => groups.extend(comments.groups.iter().cloned()),
            _ => {}
        }
    }
    (texts.join("\n\n"), groups)
}
