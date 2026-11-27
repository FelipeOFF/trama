//! The Destaques of a thread (#149, L34): excerpts of the conversation the person marked, each
//! with an optional note, to find them again later.

use crate::{HighlightId, MessageId, ThreadId, Timestamp};

/// An excerpt of a message of the thread the person marked, as "Highlight" in the interface.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Highlight {
    pub id: HighlightId,
    pub thread: ThreadId,
    /// The message the excerpt was taken from.
    pub message: MessageId,
    /// The text the person selected.
    pub excerpt: String,
    /// Where the excerpt starts in the message, in bytes of the text the transcript shows for it,
    /// to tell apart two equal excerpts of one message.
    pub offset: usize,
    /// The person's note, never blank.
    pub note: Option<String>,
    pub created_at: Timestamp,
}

/// The note as it is kept: trimmed, and none when nothing is left.
pub fn highlight_note(note: Option<&str>) -> Option<String> {
    note.map(str::trim)
        .filter(|note| !note.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "highlight_tests.rs"]
mod tests;
