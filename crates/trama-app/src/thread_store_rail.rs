//! What the card of the rail of messages tells of a message of the person (#171), as the
//! reference's `UserMessageRail`: the summary of its turn, the model that answered it, when it was
//! sent and whether the person bookmarked it. ⌘-click on a dash bookmarks its message.

use gpui::Context;
use trama_core::{MessageId, ModelRef, Timestamp};

use super::{ThreadStore, flatten};

/// What the card of a dash shows besides the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageDetails {
    /// The model of the message's turn.
    pub model: ModelRef,
    pub sent_at: Timestamp,
    /// The summary of the turn, once the auxiliary model wrote it.
    pub summary: Option<String>,
    pub bookmarked: bool,
}

impl ThreadStore {
    /// What the recorded transcript holds of the message; none for a message not recorded yet.
    pub fn message_details(&self, message: MessageId) -> Option<MessageDetails> {
        self.recorded.iter().find_map(|record| {
            let sent = record.messages.iter().find(|sent| sent.id == message)?;
            Some(MessageDetails {
                model: record.turn.model.clone(),
                sent_at: sent.created_at,
                summary: record.summary.clone(),
                bookmarked: record.bookmarks.contains(&message),
            })
        })
    }

    /// Bookmarks the message or removes its bookmark; the store reads the transcript again when
    /// the runtime tells the thread changed.
    pub fn set_message_bookmarked(
        &mut self,
        message: MessageId,
        bookmarked: bool,
        cx: &mut Context<Self>,
    ) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let changed = self.host.spawn(async move {
            runtime
                .set_message_bookmarked(thread, message, bookmarked)
                .await
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = flatten(changed.await) {
                this.update(cx, |this, cx| this.fail(&error, cx)).ok();
            }
        })
        .detach();
    }
}
