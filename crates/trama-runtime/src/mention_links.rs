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

use std::collections::HashSet;

use pulldown_cmark::{Event, Parser, Tag};
use trama_core::{Attachment, ContentBlock, ThreadId};

use crate::RuntimeError;
use crate::runtime::Inner;

/// The start of a thread's link and the link of the documentation.
const THREAD_LINK: &str = "trama://thread/";
const DOCUMENTATION_LINK: &str = "trama://docs";

/// The label of the documentation's link, as the reference's "Delta" item.
const DOCUMENTATION_LABEL: &str = "Trama";

/// The name the documentation is attached under.
const DOCUMENTATION_NAME: &str = "trama-documentation.md";
const DOCUMENTATION_INTRO: &str =
    "The person asks about using Trama. Answer from this documentation:";
const THREAD_INTRO: &str = "The conversation of the Trama thread the person mentioned.";

const README: &str = include_str!("../../../README.md");
const SETTINGS: &str = include_str!("../../../docs/settings.md");

/// The mention of the thread, with its title as the link's label.
pub fn thread_mention(thread: ThreadId, title: &str) -> String {
    let mut label = String::with_capacity(title.len());
    for character in title.chars() {
        if matches!(character, '[' | ']' | '\\' | '`' | '<' | '>') {
            label.push('\\');
        }
        label.push(if matches!(character, '\r' | '\n') {
            ' '
        } else {
            character
        });
    }
    format!("[{label}]({THREAD_LINK}{thread})")
}

/// The mention of Trama's documentation, the reference's "Ask about using Delta".
pub fn documentation_mention() -> String {
    format!("[{DOCUMENTATION_LABEL}]({DOCUMENTATION_LINK})")
}

/// What the prompt's links point to: the threads, in order and without repeats, and whether it
/// mentions the documentation.
fn mentioned(content: &[ContentBlock]) -> (Vec<ThreadId>, bool) {
    let mut threads = Vec::new();
    let mut seen = HashSet::new();
    let mut documentation = false;
    for block in content {
        let ContentBlock::Text { text } = block else {
            continue;
        };
        if !text.contains("trama://") {
            continue;
        }
        for event in Parser::new(text) {
            let Event::Start(Tag::Link { dest_url, .. }) = event else {
                continue;
            };
            if dest_url.as_ref() == DOCUMENTATION_LINK {
                documentation = true;
            }
            if let Some(id) = dest_url.strip_prefix(THREAD_LINK)
                && let Ok(thread) = id.parse::<ThreadId>()
                && seen.insert(thread)
            {
                threads.push(thread);
            }
        }
    }
    (threads, documentation)
}

/// Attaches to the prompt the conversation of each thread it mentions and the documentation, when
/// it mentions it. A thread that does not exist gets a note instead.
pub async fn attach(
    inner: &Inner,
    written: &[ContentBlock],
    content: &mut Vec<ContentBlock>,
) -> Result<(), RuntimeError> {
    let (mut threads, documentation) = mentioned(written);
    let kept = kept_attachments(written);
    threads.retain(|thread| !kept.contains(thread_attachment_name(*thread).as_str()));
    if !threads.is_empty() {
        let attached = inner
            .db
            .run(move |db| {
                let mut conversations = db.mentioned_conversations(&threads)?;
                Ok(threads
                    .into_iter()
                    .map(|thread| (thread, conversations.remove(&thread)))
                    .collect::<Vec<_>>())
            })
            .await?;
        content.extend(
            attached
                .into_iter()
                .map(|(thread, conversation)| match conversation {
                    Some(conversation) => ContentBlock::Attachment(Attachment::new(
                        thread_attachment_name(thread),
                        format!(
                            "# Thread \"{}\" ({thread})\n\n{THREAD_INTRO}\n\n{}",
                            conversation.title.as_deref().unwrap_or("Untitled"),
                            crate::thread_title::conversation_text(conversation.messages.iter()),
                        ),
                    )),
                    None => ContentBlock::Text {
                        text: format!(
                            "The thread `{thread}` that the person mentioned does not exist."
                        ),
                    },
                }),
        );
    }
    if documentation && !kept.contains(DOCUMENTATION_NAME) {
        content.push(ContentBlock::Attachment(Attachment::new(
            DOCUMENTATION_NAME,
            documentation_text(),
        )));
    }
    Ok(())
}

fn thread_attachment_name(thread: ThreadId) -> String {
    format!("thread-{thread}.md")
}

/// An edited prompt can carry the attachment already created for a link.
fn kept_attachments(written: &[ContentBlock]) -> HashSet<&str> {
    written
        .iter()
        .filter_map(|block| {
            let ContentBlock::Attachment(attachment) = block else {
                return None;
            };
            let name = attachment.name.as_str();
            let text = attachment.text.as_str();
            let generated = if name == DOCUMENTATION_NAME {
                text.starts_with(DOCUMENTATION_INTRO)
            } else {
                name.starts_with("thread-")
                    && text.starts_with("# Thread ")
                    && text.contains(THREAD_INTRO)
            };
            generated.then_some(name)
        })
        .collect()
}

/// Trama's documentation as the agent reads it to answer how to use the app.
fn documentation_text() -> String {
    format!(
        "{DOCUMENTATION_INTRO} the README and the reference of the settings, which hold every \
         configuration of Trama.\n\n\
         # README.md\n\n{README}\n\n# docs/settings.md\n\n{SETTINGS}"
    )
}

#[cfg(test)]
#[path = "mention_links_tests.rs"]
mod tests;
