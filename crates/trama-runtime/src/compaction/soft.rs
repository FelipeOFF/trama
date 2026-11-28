//! Soft compaction (#168), as the reference's: it frees context at once, with no model request,
//! by trimming old tool results while every message of the person and of the agent stays.
//!
//! The results in the last [`PRESERVE_RECENT_MESSAGES`] messages stay whole, as Jev's default.
//! An older result longer than twice [`HEAD_CHARS`] keeps its head and a note of what was cut;
//! a shorter one stays whole, so a second soft compaction does not cut a trimmed result again.
//! The marker records each trimmed result, and the requests that follow read the thread with
//! them in place of the originals. The stored transcript stays whole.

use std::collections::HashMap;

use trama_core::{
    CompactionContent, CompactionMethod, ContentBlock, Message, Purpose, TruncatedCall, Turn,
};

use super::{Billed, Compacted, Job, Measured, Method, Pending};

/// How many of the newest messages keep their tool results whole.
pub const PRESERVE_RECENT_MESSAGES: usize = 6;

/// How many characters of a trimmed result stay.
pub const HEAD_CHARS: usize = 300;

/// Why soft compaction did not compact: no old result is long enough to trim.
pub const NOTHING_TO_TRIM: &str = "no old tool result is long enough to trim";

/// Soft compaction as a [`Method`]: the marker comes out of the messages, without a request.
pub struct Soft;

impl Method for Soft {
    fn method(&self) -> CompactionMethod {
        CompactionMethod::Soft
    }

    fn billed(&self, turn: &Turn) -> Billed {
        // No request goes out, so nothing is ever recorded under these names.
        Billed {
            purpose: Purpose::CompactionSummary,
            access_provider: turn.model.provider_id.clone(),
            model_provider: None,
            model: turn.model.model_id.clone(),
            in_turn: false,
        }
    }

    fn compact<'a>(&'a self, job: Job<'a>) -> Pending<'a> {
        let compacted = match trimmed(job.messages) {
            Some(content) => Compacted::Done {
                content,
                attempts: Vec::new(),
                measured: Measured::Yes,
            },
            None => Compacted::Failed {
                message: NOTHING_TO_TRIM.to_owned(),
                attempts: Vec::new(),
            },
        };
        Box::pin(std::future::ready(compacted))
    }
}

/// The marker of the soft compaction of `messages`, as the request reads them, or `None` when no
/// old result is long enough to trim.
pub fn trimmed(messages: &[Message]) -> Option<CompactionContent> {
    let tools: HashMap<&str, &str> = messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, .. } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect();
    let old = messages.len().saturating_sub(PRESERVE_RECENT_MESSAGES);
    let truncated: Vec<TruncatedCall> = messages[..old]
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                ..
            } => head(content).map(|content| TruncatedCall {
                tool_use_id: tool_use_id.clone(),
                tool: tools
                    .get(tool_use_id.as_str())
                    .map_or_else(String::new, |tool| (*tool).to_owned()),
                content,
            }),
            _ => None,
        })
        .collect();
    (!truncated.is_empty()).then_some(CompactionContent::Soft { truncated })
}

/// The head of a result long enough to trim, with the note of how much was cut.
fn head(content: &str) -> Option<String> {
    let total = content.chars().count();
    if total <= HEAD_CHARS * 2 {
        return None;
    }
    let kept: String = content.chars().take(HEAD_CHARS).collect();
    Some(format!(
        "{kept}\n[Trimmed by soft compaction: {} more characters of this tool result were removed.]",
        total - HEAD_CHARS
    ))
}

#[cfg(test)]
#[path = "soft_tests.rs"]
mod tests;
