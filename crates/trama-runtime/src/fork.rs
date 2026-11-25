//! The fork of a thread (L32, L39, #142): a new thread, in the same checkout, that starts with the
//! transcript of another through one of its messages and goes on from there. The thread it came
//! from does not change. Send to Fork sends a prompt to a new fork, and Start Review opens a fork
//! whose first turn walks through the changes of the thread ("Creates a fork that walks through
//! the changes.").

use trama_core::{MessageId, Thread, ThreadId};
use trama_db::ForkKind;

use crate::{InstanceEvent, Prompt, Runtime, RuntimeError, Sent, TurnHandle};

/// What the review fork asks the agent first.
pub const REVIEW_PROMPT: &str = "Walk through the changes made in this thread so far. Inspect \
the repository to see them as they are now, then present them in an order that is easy to \
follow: what each change does, why it is there and how the pieces connect. Point out anything \
that looks wrong, risky or unfinished. This is a review, not a request to change code: do not \
modify any files.";

impl Runtime {
    /// Forks the thread through the message `through`, inclusive, or through its last finished
    /// turn: a new thread in the same checkout, with its title, that shows below it and that the
    /// person counts as having seen. Nothing of the thread changes.
    ///
    /// Only the submitted conversation forks: a message of the turn under way refuses with
    /// [`trama_db::DbError::MessageNotForkable`], and without `through` that turn stays out.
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
        prompt: Prompt,
    ) -> Result<(Thread, Sent), RuntimeError> {
        let fork = self.fork(thread, None, ForkKind::Plain).await?;
        let sent = self.prompt_thread(fork.id, prompt).await?;
        Ok((fork, sent))
    }

    /// Start Review (L32): forks the thread through its last finished turn and opens in the fork
    /// a turn that walks through the changes, with [`REVIEW_PROMPT`].
    pub async fn start_review(
        &self,
        thread: ThreadId,
    ) -> Result<(Thread, TurnHandle), RuntimeError> {
        let fork = self.fork(thread, None, ForkKind::Review).await?;
        match self
            .prompt_thread(fork.id, Prompt::text(REVIEW_PROMPT))
            .await?
        {
            Sent::Started(handle) => Ok((fork, handle)),
            // Nothing else runs in the fork the runtime has just made.
            Sent::Queued(_) => Err(RuntimeError::Db(trama_db::DbError::ThreadRunning {
                thread: fork.id.to_string(),
            })),
        }
    }

    async fn fork(
        &self,
        thread: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
    ) -> Result<Thread, RuntimeError> {
        let events = self.inner.events.clone();
        self.inner
            .db
            .run(move |db| {
                let fork = db.fork_thread(thread, through, kind)?;
                events.send(InstanceEvent::ThreadCreated {
                    thread: fork.id,
                    workspace: fork.workspace_id,
                });
                Ok(fork)
            })
            .await
    }
}
