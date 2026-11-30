//! The comment chains of a thread (#177): the comments the person's messages delivered, each with
//! the agent's `<comment-reply>` answers since, read back from the transcript, and the comment the
//! person has not sent yet, kept so it comes back when the thread opens again (L87).

use trama_core::{CommentGroup, CommentThread, ThreadId, comment_threads};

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

    /// The comment the person writes on an excerpt of the thread and has not sent: the excerpt's
    /// group, with the comment being written as the last entry of its chain.
    pub async fn comment_draft(
        &self,
        thread: ThreadId,
    ) -> Result<Option<CommentGroup>, RuntimeError> {
        self.inner.db.run(move |db| db.comment_draft(thread)).await
    }

    /// Keeps the comment the person has not sent, in place of the one the thread had; `None`
    /// drops it, once it is sent, cancelled or turned into a note.
    pub async fn set_comment_draft(
        &self,
        thread: ThreadId,
        draft: Option<CommentGroup>,
    ) -> Result<(), RuntimeError> {
        let clearing = draft.is_none();
        let write = self
            .inner
            .db
            .run(move |db| db.set_comment_draft(thread, draft.as_ref()));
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
}
