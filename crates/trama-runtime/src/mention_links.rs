//! The mentions of a thread and of Trama's documentation (#173), as the reference's `@` picker.
//!
//! The composer puts a link in the prompt, as the reference stores a thread mention:
//! `[title](trama://thread/<id>)` for a thread and `[Trama](trama://docs)` for "Ask about using
//! Trama". The link stays in the text, and the runtime attaches what it points to: the
//! conversation of the thread, or Trama's documentation (the README and `docs/settings.md`). Each
//! goes as an attachment of the message (L46), which the model reads on demand by its URI and an
//! external agent gets inline. The reference's agent reads a mentioned thread with its threads
//! tool and loads its documentation as the built-in `delta-help` skill; Trama has neither, so the
//! attachment carries the text.

use trama_core::{Attachment, ContentBlock, ThreadId};
use trama_db::DbError;

use crate::RuntimeError;
use crate::runtime::Inner;

/// The start of a thread's link and the link of the documentation.
const THREAD_LINK: &str = "trama://thread/";
const DOCUMENTATION_LINK: &str = "trama://docs";

/// The label of the documentation's link, as the reference's "Delta" item.
const DOCUMENTATION_LABEL: &str = "Trama";

/// The name the documentation is attached under.
const DOCUMENTATION_NAME: &str = "trama-documentation.md";

const README: &str = include_str!("../../../README.md");
const SETTINGS: &str = include_str!("../../../docs/settings.md");

/// The length of a thread id in its text form.
const ID_LENGTH: usize = 36;

/// The mention of the thread, with its title as the link's label.
pub fn thread_mention(thread: ThreadId, title: &str) -> String {
    let mut label = String::with_capacity(title.len());
    for character in title.chars() {
        if matches!(character, '[' | ']' | '\\') {
            label.push('\\');
        }
        label.push(character);
    }
    format!("[{label}]({THREAD_LINK}{thread})")
}

/// The mention of Trama's documentation, the reference's "Ask about using Delta".
pub fn documentation_mention() -> String {
    format!("[{DOCUMENTATION_LABEL}]({DOCUMENTATION_LINK})")
}

/// What the prompt's links point to: the threads, in order and without repeats, and whether it
/// mentions the documentation.
fn mentioned(content: &[ContentBlock]) -> (Vec<String>, bool) {
    let mut threads: Vec<String> = Vec::new();
    let mut documentation = false;
    for block in content {
        let ContentBlock::Text { text } = block else {
            continue;
        };
        for (at, _) in text.match_indices(THREAD_LINK) {
            let id = text[at + THREAD_LINK.len()..]
                .chars()
                .take_while(|character| character.is_ascii_hexdigit() || *character == '-')
                .collect::<String>();
            if id.len() == ID_LENGTH && !threads.contains(&id) {
                threads.push(id);
            }
        }
        documentation |= text.contains(&format!("({DOCUMENTATION_LINK})"));
    }
    (threads, documentation)
}

/// Attaches to the prompt the conversation of each thread it mentions and the documentation, when
/// it mentions it. A thread that does not exist gets a note instead.
pub async fn attach(inner: &Inner, content: &mut Vec<ContentBlock>) -> Result<(), RuntimeError> {
    let (threads, documentation) = mentioned(content);
    for id in threads {
        let Ok(thread) = id.parse::<ThreadId>() else {
            continue;
        };
        let read = inner
            .db
            .run(move |db| match db.load_transcript(thread) {
                Ok(transcript) => Ok(Some(transcript)),
                Err(DbError::NotFound { .. }) => Ok(None),
                Err(error) => Err(error),
            })
            .await?;
        content.push(match read {
            Some(transcript) => ContentBlock::Attachment(Attachment::new(
                format!("thread-{thread}.md"),
                format!(
                    "# Thread \"{}\" ({thread})\n\nThe conversation of the Trama thread the \
                     person mentioned.\n\n{}",
                    transcript.thread.title.as_deref().unwrap_or("Untitled"),
                    crate::thread_title::conversation(&transcript, &[]),
                ),
            )),
            None => ContentBlock::Text {
                text: format!("The thread `{thread}` that the person mentioned does not exist."),
            },
        });
    }
    if documentation {
        content.push(ContentBlock::Attachment(Attachment::new(
            DOCUMENTATION_NAME,
            documentation_text(),
        )));
    }
    Ok(())
}

/// Trama's documentation as the agent reads it to answer how to use the app.
fn documentation_text() -> String {
    format!(
        "The person asks about using Trama. Answer from this documentation: the README and the \
         reference of the settings, which hold every configuration of Trama.\n\n\
         # README.md\n\n{README}\n\n# docs/settings.md\n\n{SETTINGS}"
    )
}

#[cfg(test)]
#[path = "mention_links_tests.rs"]
mod tests;
