//! The Destaques of a thread (#149, L34): the person marks an excerpt of the conversation, with an
//! optional note ("Highlight Selection" and "Highlight Selection With Note"), and finds it again
//! in the Highlights panel. Every change reaches every reader of the instance as
//! [`InstanceEvent::HighlightsChanged`].

use trama_core::{Highlight, HighlightId, MessageId, ThreadId};

use crate::instance_events::InstanceEvent;
use crate::runtime::refresh_redaction;
use crate::{Runtime, RuntimeError};

/// An excerpt of a message of the thread to highlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHighlight {
    /// The message the excerpt was taken from.
    pub message: MessageId,
    pub excerpt: String,
    /// Where the excerpt starts in the message's transcript text with folds open, in bytes.
    pub offset: usize,
    pub note: Option<String>,
}

impl Runtime {
    /// Keeps the excerpt as a highlight of the thread. A blank note is none; a blank excerpt is
    /// refused with [`trama_db::DbError::EmptyHighlight`], and a message of another thread as not
    /// found.
    pub async fn add_highlight(
        &self,
        thread: ThreadId,
        highlight: NewHighlight,
    ) -> Result<Highlight, RuntimeError> {
        let checkout = self
            .inner
            .db
            .run(move |db| Ok(db.thread(thread)?.checkout_id))
            .await?;
        let redactions = refresh_redaction(&self.inner, checkout).await?;
        let added = crate::redaction::CURRENT
            .scope(
                redactions,
                self.inner.db.run(move |db| {
                    db.add_highlight(
                        thread,
                        highlight.message,
                        &highlight.excerpt,
                        highlight.offset,
                        highlight.note.as_deref(),
                    )
                }),
            )
            .await?;
        self.inner
            .events
            .send(InstanceEvent::HighlightsChanged { thread });
        Ok(added)
    }

    /// The highlights of the thread, the newest first.
    pub async fn highlights(&self, thread: ThreadId) -> Result<Vec<Highlight>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.thread_highlights(thread))
            .await
    }

    /// Deletes the thread's highlight; `false` when the thread had no such highlight, such as one
    /// another view deleted already.
    pub async fn delete_highlight(
        &self,
        thread: ThreadId,
        highlight: HighlightId,
    ) -> Result<bool, RuntimeError> {
        let deleted = self
            .inner
            .db
            .run(move |db| db.delete_highlight(thread, highlight))
            .await?;
        if deleted {
            self.inner
                .events
                .send(InstanceEvent::HighlightsChanged { thread });
        }
        Ok(deleted)
    }
}
