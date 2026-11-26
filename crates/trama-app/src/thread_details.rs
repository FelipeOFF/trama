//! "View Details" of a thread (L32), the reference's "Thread Details" modal.
//!
//! It shows what Trama keeps of the thread: its title, id, dates, status and checkout, the
//! statistics of its transcript, its model, tokens and cost, and the metadata the title request
//! generated.

use trama_core::external::{ExternalBlock, ExternalContent, MessageKind};
use trama_core::{ContentBlock, Role, ThreadId, ThreadMetadata, ThreadStatus, Timestamp};
use trama_runtime::{Runtime, RuntimeError, Transcript};

/// One section of the modal: its heading and its rows, each a label and a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub heading: &'static str,
    pub rows: Vec<(&'static str, String)>,
}

/// What the "Thread Details" modal shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadDetails {
    pub thread: ThreadId,
    pub sections: Vec<Section>,
}

/// What the transcript holds, counted as the reference counts it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Statistics {
    user_messages: usize,
    assistant_messages: usize,
    thinking_blocks: usize,
    tool_calls: usize,
    characters: usize,
}

impl Statistics {
    fn count_block(&mut self, role: Role, block: &ContentBlock) {
        match block {
            ContentBlock::Text { text }
                if role != Role::User || !crate::transcript::is_notice(text) =>
            {
                self.characters += text.chars().count();
            }
            ContentBlock::Thinking(_) => self.thinking_blocks += 1,
            ContentBlock::ToolUse { .. } | ContentBlock::External(ExternalBlock::ToolCall(_)) => {
                self.tool_calls += 1;
            }
            ContentBlock::External(ExternalBlock::Message(message)) => match message.kind {
                MessageKind::Thought => self.thinking_blocks += 1,
                MessageKind::Agent => {
                    self.characters += message
                        .content
                        .iter()
                        .map(|block| match block {
                            ExternalContent::Text { text } => text.chars().count(),
                            _ => 0,
                        })
                        .sum::<usize>();
                }
                MessageKind::User => {}
            },
            _ => {}
        }
    }
}

fn statistics(transcript: &Transcript) -> Statistics {
    let mut counted = Statistics::default();
    for message in transcript.turns.iter().flat_map(|record| &record.messages) {
        match message.role {
            Role::User
                if message.content.iter().any(|block| match block {
                    ContentBlock::Text { text } => !crate::transcript::is_notice(text),
                    ContentBlock::Image(_) | ContentBlock::Attachment(_) => true,
                    _ => false,
                }) =>
            {
                counted.user_messages += 1;
            }
            Role::Assistant => counted.assistant_messages += 1,
            _ => {}
        }
        for block in &message.content {
            counted.count_block(message.role, block);
        }
    }
    counted
}

/// The time as the reference writes it: `%Y-%m-%d %H:%M:%S UTC`.
pub fn utc(at: Timestamp) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
        |_| at.as_millis().to_string(),
        |time| time.strftime("%Y-%m-%d %H:%M:%S UTC").to_string(),
    )
}

const fn status_name(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "Idle",
        ThreadStatus::Running => "Running",
        ThreadStatus::Failed => "Failed",
    }
}

impl ThreadDetails {
    /// Reads the details of the thread from the runtime.
    pub async fn load(runtime: &Runtime, thread: ThreadId) -> Result<Self, RuntimeError> {
        let transcript = runtime.transcript(thread).await?;
        let project = runtime.thread_project(thread).await?;
        let place = if let Some(project) = project {
            let root = match runtime.thread_isolation(thread).await? {
                Some(isolation) if isolation.is_live() => isolation.root,
                _ => runtime.thread_checkout(thread).await?.root,
            };
            Some((project.name, root.display().to_string()))
        } else {
            None
        };
        let metadata = runtime.thread_metadata(thread).await?;
        let usage = runtime.thread_usage_report(thread, None).await?;
        let cost = usage
            .total
            .costs
            .iter()
            .map(|cost| format!("{:.2} {}", cost.amount, cost.currency))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(Self::new(
            &transcript,
            place,
            metadata.as_ref(),
            (usage.total.usage, cost),
        ))
    }

    /// The details from what was read: the project and checkout, if the thread has a project,
    /// the generated metadata and the thread's token usage with its cost.
    fn new(
        transcript: &Transcript,
        place: Option<(String, String)>,
        metadata: Option<&ThreadMetadata>,
        (usage, cost): (trama_core::TokenUsage, String),
    ) -> Self {
        let thread = &transcript.thread;
        let status = ThreadStatus::derive(transcript.turns.last().map(|record| &record.turn.state));
        let mut overview = vec![
            (
                "Title",
                thread
                    .title
                    .clone()
                    .unwrap_or_else(|| crate::sidebar_data::UNTITLED.to_owned()),
            ),
            ("Thread ID", thread.id.to_string()),
            ("Created", utc(thread.created_at)),
            ("Status", status_name(status).to_owned()),
        ];
        if let Some(at) = thread.last_prompted_at {
            overview.push(("Last Prompted", utc(at)));
        }
        match place {
            Some((project, root)) => {
                overview.push(("Project", project));
                overview.push(("Checkout", root));
            }
            None => overview.push(("Project", "No Project".to_owned())),
        }
        let counted = statistics(transcript);
        let model = transcript.turns.last().map_or_else(
            || "Unavailable".to_owned(),
            |record| record.turn.model.model_id.clone(),
        );
        let tokens = vec![
            ("Model", model),
            ("Input tokens", usage.input.to_string()),
            ("Output tokens", usage.output.to_string()),
            ("Cache creation input tokens", usage.cache_write.to_string()),
            ("Cache read input tokens", usage.cache_read.to_string()),
            (
                "Cost",
                if cost.is_empty() {
                    "Unavailable".to_owned()
                } else {
                    cost
                },
            ),
        ];
        let generated = metadata.map_or_else(
            || {
                vec![(
                    "Summary",
                    "Search metadata has not been generated for this thread yet.".to_owned(),
                )]
            },
            |metadata| {
                vec![
                    ("Summary", metadata.summary.clone()),
                    ("Topics", metadata.keywords.join(", ")),
                    ("Goals", metadata.intents.join(", ")),
                ]
            },
        );
        Self {
            thread: thread.id,
            sections: vec![
                Section {
                    heading: "Thread",
                    rows: overview,
                },
                Section {
                    heading: "Statistics",
                    rows: vec![
                        ("User messages", counted.user_messages.to_string()),
                        ("Assistant messages", counted.assistant_messages.to_string()),
                        ("Thinking blocks", counted.thinking_blocks.to_string()),
                        ("Tool calls", counted.tool_calls.to_string()),
                        ("Characters", counted.characters.to_string()),
                    ],
                },
                Section {
                    heading: "Token usage",
                    rows: tokens,
                },
                Section {
                    heading: "Generated Metadata",
                    rows: generated,
                },
            ],
        }
    }

    /// The value of the row with the label, in any section.
    pub fn value(&self, label: &str) -> Option<&str> {
        self.sections
            .iter()
            .flat_map(|section| &section.rows)
            .find(|(name, _)| *name == label)
            .map(|(_, value)| value.as_str())
    }
}
