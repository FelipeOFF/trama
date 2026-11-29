//! The comment chains of a thread (#177): the comments the person's messages delivered, each with
//! the agent's `<comment-reply>` answers since, read back from the transcript.

use trama_core::{CommentThread, ThreadId, comment_threads};

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// The thread's comment chains, in the order they were first delivered.
    pub async fn comment_threads(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<CommentThread>, RuntimeError> {
        let transcript = self.transcript(thread).await?;
        let messages: Vec<_> = transcript
            .turns
            .into_iter()
            .flat_map(|record| record.messages)
            .collect();
        Ok(comment_threads(&messages))
    }
}
