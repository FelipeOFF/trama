//! `read_thread`: the agent reads a Trama thread by its id (#173, L84), as the reference's threads
//! tool reads a mentioned thread. The person mentions a thread as a `trama://thread/<id>` link,
//! and the tool returns its conversation a page at a time: a page has at most the 16 KiB of a
//! retained output's page, as the reference's tool, which sums up a transcript past 16 KiB.
//!
//! The conversation is the database's, which keeps it redacted, and the executor redacts the
//! result once more, as every tool's (J40).

use serde::Deserialize;
use serde_json::{Value, json};
use trama_core::ThreadId;
use trama_llm::ToolDefinition;

use super::pages::{noted, split};
use super::{Tool, ToolContext, ToolFuture, ToolOutput, parse};

pub const NAME: &str = "read_thread";

pub struct ReadThread;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    thread_id: String,
    #[serde(default = "first")]
    page: u32,
}

const fn first() -> u32 {
    1
}

impl Tool for ReadThread {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_owned(),
            description: "Reads the conversation of a Trama thread by its id, one numbered page \
                          at a time. The person mentions a thread as a Markdown link to \
                          `trama://thread/<id>`; read it when the request depends on what that \
                          thread said or did. Each page ends with how many pages there are."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "thread_id": {
                        "type": "string",
                        "description": "The thread's id, the part after `trama://thread/` in \
                                        its link.",
                    },
                    "page": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "The one-based page number to read. Defaults to 1.",
                    },
                },
                "required": ["thread_id"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        let thread = input["thread_id"].as_str().unwrap_or_default();
        match input["page"].as_u64() {
            Some(page) => format!("{thread} page {page}"),
            None => thread.to_owned(),
        }
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(read(input, &context).await) })
    }
}

async fn read(input: Value, context: &ToolContext) -> Result<String, String> {
    let input: Input = parse(input)?;
    let id = input.thread_id.trim();
    let thread: ThreadId = id.parse().map_err(|_| {
        format!("`{id}` is not a thread id; use the id of a `trama://thread/<id>` link.")
    })?;
    let db = context
        .threads
        .clone()
        .ok_or_else(|| "Threads can only be read during a turn.".to_owned())?;
    let conversation = db
        .run(move |db| Ok(db.mentioned_conversations(&[thread])?.remove(&thread)))
        .await
        .map_err(|error| format!("The thread cannot be read: {error}"))?
        .ok_or_else(|| format!("There is no thread `{thread}`."))?;
    let text = format!(
        "# Thread \"{}\" ({thread})\n\n{}",
        conversation.title.as_deref().unwrap_or("Untitled"),
        crate::thread_title::conversation_text(conversation.messages.iter()).trim_end(),
    );
    let text = context.redactions.text(&text);
    let pages = split(&text);
    let count = pages.len();
    let index = usize::try_from(input.page).unwrap_or(usize::MAX);
    let Some(page) = index.checked_sub(1).and_then(|at| pages.get(at)) else {
        return Err(format!(
            "The thread `{thread}` has {count} pages; page {} does not exist.",
            input.page
        ));
    };
    let note = if index < count {
        format!(
            "Page {index} of {count}. Read the next page with {{\"thread_id\": \"{thread}\", \"page\": {}}}.",
            index + 1
        )
    } else {
        format!("Page {index} of {count}.")
    };
    Ok(noted(page, &note))
}
