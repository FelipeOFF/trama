//! The comments the person writes on excerpts and has not sent (#177, L87; #196): the store keeps
//! them with the thread as she writes, and hands them back to the view when the thread opens
//! again, as the reference keeps its pending comments in its `CommentSet`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::Context;
use tokio::sync::{mpsc, oneshot};
use trama_core::{CommentGroup, ContentBlock, ThreadId, TurnId};

use super::{CommentDelivery, ThreadStore, flatten};
use crate::host::Host;

/// Where the store keeps the unsent comments.
pub(super) struct CommentDraft {
    saves: mpsc::UnboundedSender<DraftWrite>,
    saved: Arc<AtomicU64>,
    revision: u64,
    current: Vec<CommentGroup>,
    sending: Vec<CommentGroup>,
    /// The comments kept from before, until the transcript can place them.
    restored: Vec<CommentGroup>,
}

enum DraftWrite {
    Change(u64, Vec<CommentGroup>, Vec<CommentGroup>),
    Flush(oneshot::Sender<bool>),
}

impl CommentDraft {
    pub(super) fn new(host: &Arc<Host>, thread: ThreadId) -> Self {
        let (saves, mut queued) = mpsc::unbounded_channel();
        let saved = Arc::new(AtomicU64::new(0));
        let written = Arc::clone(&saved);
        let runtime = host.runtime().clone();
        drop(host.spawn(async move {
            let mut batch = DraftChanges::default();
            while let Some(mut next) = queued.recv().await {
                let flush = loop {
                    match next {
                        DraftWrite::Change(revision, removed, updated) => {
                            batch.extend(revision, removed, updated);
                        }
                        DraftWrite::Flush(reply) => break Some(reply),
                    }
                    match queued.try_recv() {
                        Ok(message) => next = message,
                        Err(_) => break None,
                    }
                };
                let ok = batch.write(&runtime, thread, &written).await;
                if let Some(reply) = flush {
                    let _ = reply.send(ok);
                }
            }
        }));
        Self {
            saves,
            saved,
            revision: 0,
            current: Vec::new(),
            sending: Vec::new(),
            restored: Vec::new(),
        }
    }

    fn save(&mut self, removed: Vec<CommentGroup>, updated: Vec<CommentGroup>) {
        self.revision += 1;
        let _ = self
            .saves
            .send(DraftWrite::Change(self.revision, removed, updated));
    }
}

#[derive(Default)]
struct DraftChanges {
    revision: u64,
    removed: Vec<CommentGroup>,
    updated: Vec<CommentGroup>,
}

impl DraftChanges {
    fn extend(
        &mut self,
        revision: u64,
        mut removed: Vec<CommentGroup>,
        updated: Vec<CommentGroup>,
    ) {
        self.revision = revision;
        self.updated.retain(|group| !removed.contains(group));
        self.removed.append(&mut removed);
        merge_groups(&mut self.updated, updated);
    }

    async fn write(
        &mut self,
        runtime: &trama_runtime::Runtime,
        thread: ThreadId,
        saved: &AtomicU64,
    ) -> bool {
        if self.removed.is_empty() && self.updated.is_empty() {
            return true;
        }
        match runtime
            .update_pending_comments(thread, self.removed.clone(), self.updated.clone())
            .await
        {
            Ok(()) => {
                self.removed.clear();
                self.updated.clear();
                saved.store(self.revision, Ordering::Release);
                true
            }
            Err(error) => {
                tracing::warn!(%thread, %error, "the unsent comments could not be kept");
                false
            }
        }
    }
}

fn merge_groups(current: &mut Vec<CommentGroup>, incoming: Vec<CommentGroup>) {
    for group in incoming {
        if let Some(existing) = current
            .iter_mut()
            .find(|existing| existing.same_chain(&group))
        {
            *existing = group;
        } else {
            current.push(group);
        }
    }
}

/// The turn the store sent and follows, with the draft's text, so that interrupting it before
/// the agent answers gives the text back (#196).
pub(super) struct SentTurn {
    pub(super) turn: TurnId,
    pub(super) text: Option<String>,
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
                Ok(mut pending) => {
                    let draft = &mut this.comment_draft;
                    pending.retain(|group| {
                        !draft
                            .current
                            .iter()
                            .any(|current| current.same_chain(group))
                    });
                    draft.current.extend(pending.iter().cloned());
                    draft.restored.extend(pending);
                    this.offer_comment_draft();
                    cx.notify();
                }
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

    /// Keeps an individual edit without replacing drafts made in other views.
    pub(crate) fn keep_comment_draft(
        &mut self,
        target: &CommentGroup,
        group: Option<CommentGroup>,
    ) {
        let draft = &mut self.comment_draft;
        let existing = draft
            .current
            .iter()
            .position(|group| group.same_chain(target));
        if existing.is_some_and(|i| group.as_ref() == draft.current.get(i)) {
            return;
        }
        let removed = existing
            .map(|i| draft.current.remove(i))
            .into_iter()
            .collect::<Vec<_>>();
        let updated = group.into_iter().collect::<Vec<_>>();
        if removed.is_empty() && updated.is_empty() {
            return;
        }
        draft.current.extend(updated.iter().cloned());
        draft.save(removed, updated);
    }

    pub(crate) fn comment_draft_is_busy(&self) -> bool {
        let draft = &self.comment_draft;
        !draft.sending.is_empty() || draft.saved.load(Ordering::Acquire) != draft.revision
    }

    /// A new view of a surviving store can use the in-memory comments, including unsaved edits.
    pub(crate) fn reopen_comment_draft(&mut self, cx: &mut Context<Self>) {
        let draft = &mut self.comment_draft;
        self.rejected_comments.clear();
        draft.restored = draft
            .current
            .iter()
            .filter(|group| !draft.sending.contains(group))
            .cloned()
            .collect();
        self.offer_comment_draft();
        cx.notify();
    }

    pub(crate) const fn sending_comments(&self) -> bool {
        !self.comment_draft.sending.is_empty()
    }

    pub(super) fn begin_comment_delivery(&mut self, groups: &[CommentGroup]) {
        self.comment_draft.sending = groups.to_vec();
    }

    pub(super) fn comment_delivery_groups(&self) -> Vec<CommentGroup> {
        self.comment_draft.sending.clone()
    }

    pub(super) fn flush_comment_draft(&self) -> oneshot::Receiver<bool> {
        let (flush, flushed) = oneshot::channel();
        let _ = self.comment_draft.saves.send(DraftWrite::Flush(flush));
        flushed
    }

    pub(super) fn finish_comment_delivery(
        &mut self,
        delivery: &CommentDelivery,
        cx: &Context<Self>,
    ) {
        let draft = &mut self.comment_draft;
        let groups = std::mem::take(&mut draft.sending);
        match delivery {
            CommentDelivery::Recorded => draft.current.retain(|group| !groups.contains(group)),
            CommentDelivery::Changed => {
                draft.current.retain(|group| !groups.contains(group));
                self.load_comment_draft(cx);
            }
            CommentDelivery::Rejected => self.rejected_comments.extend(groups),
        }
    }

    pub(super) fn remove_saved_comments(&mut self, groups: Vec<CommentGroup>) {
        let draft = &mut self.comment_draft;
        draft.current.retain(|group| !groups.contains(group));
        draft.save(groups, Vec::new());
    }

    /// Takes back the turn the person interrupted before the agent answered (#196): its text
    /// goes back to the draft and its comments back to the pending ones, as the reference's
    /// `restore_comments_delivered_with_message`.
    pub(super) fn withdraw_interrupted(&mut self, cx: &Context<Self>) {
        let Some(turn) = self.stopped_turn.take() else {
            return;
        };
        let sent = self.sent_turn.take().filter(|sent| sent.turn == turn);
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        self.withdrawing = Some(turn);
        let withdrawn = self
            .host
            .spawn(async move { runtime.withdraw_unanswered_turn(thread, turn).await });
        cx.spawn(async move |this, cx| {
            let withdrawn = flatten(withdrawn.await);
            this.update(cx, |this, cx| {
                if this.withdrawing == Some(turn) {
                    this.withdrawing = None;
                }
                match withdrawn {
                Ok(Some(content)) => {
                    let (text, groups) = this.prompt_parts(content);
                    let text = sent.and_then(|sent| sent.text).unwrap_or(text);
                    if !text.is_empty() {
                        this.rejected.push(text);
                    }
                    let mut groups = groups;
                    groups.retain(|group| !this.comment_draft.current.iter().any(|current| current.same_chain(group)));
                    this.comment_draft.current.extend(groups.iter().cloned());
                    this.rejected_comments.extend(groups);
                    // The turn is gone from the thread, so no snapshot will hold it.
                    this.live.retain(|live| live.turn != turn);
                    this.reload(cx);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%thread, %error, "the interrupted turn could not be taken back");
                }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn prompt_parts(&mut self, content: Vec<ContentBlock>) -> (String, Vec<CommentGroup>) {
        let mut texts = Vec::new();
        let mut groups = Vec::new();
        for block in content {
            match block {
                ContentBlock::Text { text } => {
                    if let Some(crate::transcript::Piece::User(text)) =
                        crate::transcript::user_text(&text, None, 0)
                    {
                        texts.push(text);
                    }
                }
                ContentBlock::Image(image) => texts.push(super::composer::image_line(&image.asset)),
                ContentBlock::Attachment(attachment) => {
                    let id = self.add_attachment(attachment.clone());
                    texts.push(super::composer::attachment_line(&id, &attachment));
                }
                ContentBlock::Comments(comments) => groups.extend(comments.groups),
                _ => {}
            }
        }
        (texts.join("\n\n"), groups)
    }
}
