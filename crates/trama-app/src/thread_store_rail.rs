//! What the card of the rail of messages tells of a message of the person (#171), as the
//! reference's `UserMessageRail`: the summary of its turn, the model that answered it, when it was
//! sent and whether the person bookmarked it. ⌘-click on a dash bookmarks its message.

use gpui::Context;
use trama_core::{MessageId, ModelRef, Role, Timestamp};
use trama_runtime::TurnRecord;

use super::{ThreadStore, flatten};

/// What the card of a dash shows besides the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageDetails<'a> {
    /// The model of the message's turn.
    pub model: &'a ModelRef,
    pub sent_at: Timestamp,
    /// The summary of the turn, once the auxiliary model wrote it.
    pub summary: Option<&'a str>,
    pub bookmarked: bool,
}

impl ThreadStore {
    pub(super) fn index_rail_messages(&mut self, records: &[TurnRecord]) {
        self.rail_messages.clear();
        for (turn_index, record) in records.iter().enumerate() {
            for (message_index, message) in record.messages.iter().enumerate() {
                if message.role == Role::User {
                    self.rail_messages
                        .insert(message.id, (turn_index, message_index));
                }
            }
        }
    }

    /// What the recorded transcript holds of the message; none for a message not recorded yet.
    pub fn message_details(&self, message: MessageId) -> Option<MessageDetails<'_>> {
        let &(turn_index, message_index) = self.rail_messages.get(&message)?;
        let record = &self.recorded[turn_index];
        Some(MessageDetails {
            model: &record.turn.model,
            sent_at: record.messages[message_index].created_at,
            summary: record.summary.as_deref(),
            bookmarked: record.bookmarks.contains(&message),
        })
    }

    /// Bookmarks the message or removes its bookmark; the store reads the transcript again when
    /// the runtime tells the thread changed.
    pub fn toggle_message_bookmark(&mut self, message: MessageId, cx: &mut Context<Self>) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let changed = self
            .host
            .spawn(async move { runtime.toggle_message_bookmark(thread, message).await });
        cx.spawn(async move |this, cx| {
            if let Err(error) = flatten(changed.await) {
                this.update(cx, |this, cx| this.fail(&error, cx)).ok();
            }
        })
        .detach();
    }
}
