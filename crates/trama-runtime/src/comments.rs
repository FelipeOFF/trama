//! The comment chains of a thread (#177): the comments the person's messages delivered, each with
//! the agent's `<comment-reply>` answers since, read back from the transcript, and the comments
//! the person has not sent yet, kept so they come back when the thread opens again (L87, #196).

use trama_core::{CommentGroup, CommentThread, ContentBlock, ThreadId, TurnId, comment_threads};

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// The thread's comment chains, in the order they were first delivered.
    pub async fn comment_threads(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<CommentThread>, RuntimeError> {
        let transcript = self.transcript(thread).await?;
        Ok(comment_threads(
            transcript.turns.iter().flat_map(|record| &record.messages),
        ))
    }

    /// The comments the person writes on excerpts of the thread and has not sent: each the
    /// excerpt's group, with the comment being written as the last entry of its chain.
    pub async fn pending_comments(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<CommentGroup>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.pending_comments(thread))
            .await
    }

    /// Keeps the comments the person has not sent, in place of the ones the thread had; an empty
    /// list drops them, once they are sent, cancelled or turned into notes.
    pub async fn set_pending_comments(
        &self,
        thread: ThreadId,
        pending: Vec<CommentGroup>,
    ) -> Result<(), RuntimeError> {
        let clearing = pending.is_empty();
        let write = self
            .inner
            .db
            .run(move |db| db.set_pending_comments(thread, &pending));
        if clearing {
            return write.await;
        }
        let checkout = self
            .inner
            .db
            .run(move |db| Ok(db.thread(thread)?.checkout_id))
            .await?;
        let redactions = crate::runtime::refresh_redaction(&self.inner, checkout).await?;
        crate::redaction::CURRENT.scope(redactions, write).await
    }

    /// Applies the view's edits without replacing drafts written by other views.
    pub async fn update_pending_comments(
        &self,
        thread: ThreadId,
        removed: Vec<CommentGroup>,
        updated: Vec<CommentGroup>,
    ) -> Result<(), RuntimeError> {
        let checkout = self
            .inner
            .db
            .run(move |db| Ok(db.thread(thread)?.checkout_id))
            .await?;
        let redactions = crate::runtime::refresh_redaction(&self.inner, checkout).await?;
        let write = self
            .inner
            .db
            .run(move |db| db.update_pending_comments(thread, &removed, &updated));
        crate::redaction::CURRENT.scope(redactions, write).await
    }

    /// Takes back the turn the person interrupted before the agent answered (#196), as the
    /// reference's `interrupt_generation`: the turn goes away, its comments go back to the
    /// thread's unsent comments, and its prompts' content comes back for the draft. `None` leaves
    /// the thread as it was: the agent answered, another turn followed, or the turn is open.
    pub async fn withdraw_unanswered_turn(
        &self,
        thread: ThreadId,
        turn: TurnId,
    ) -> Result<Option<Vec<ContentBlock>>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.withdraw_unanswered_turn(thread, turn))
            .await
    }
}
