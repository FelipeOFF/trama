//! The mentions of a thread and of Trama's help (#173), as the reference's `@` picker.
//!
//! The composer puts a link in the prompt, as the reference stores a thread mention, and nothing
//! is attached to it: `[title](trama://thread/<id>)` for a thread, which the agent reads with the
//! `read_thread` tool, and `[Trama](trama://skill/trama-help)` for "Ask about using Trama", which
//! points to the built-in `trama-help` skill, as the reference's `delta-help`. An external agent
//! gets the link as text, as in the reference.

/// The start of a thread's link and the link of the help skill.
pub const THREAD_LINK: &str = "trama://thread/";
const HELP_LINK: &str = "trama://skill/trama-help";

/// The label of the help's link, as the reference's "Delta" item.
const HELP_LABEL: &str = "Trama";

/// The mention of the thread, with its title as the link's label.
pub fn thread_mention(thread: trama_core::ThreadId, title: &str) -> String {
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

/// The mention of Trama's help, the reference's "Ask about using Delta": a link to the built-in
/// `trama-help` skill.
pub fn documentation_mention() -> String {
    format!("[{HELP_LABEL}]({HELP_LINK})")
}
