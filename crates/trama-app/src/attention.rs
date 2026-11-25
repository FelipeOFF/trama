//! What needs the person (L18, #138), in the words of the reference: a turn waiting for input,
//! the usage limit and the time the turn resumes alone, and the cards of the requests.

use trama_core::Timestamp;
use trama_runtime::{ElicitationMode, OpenRequest, PersonRequest};

/// The row of a thread whose turn waits for an answer, as the reference.
pub const WAITING_FOR_INPUT: &str = "Waiting for input";
/// The card of a request to run something.
pub const NEEDS_APPROVAL: &str = "Needs approval";
/// The card of a question.
pub const NEEDS_INPUT: &str = "Needs input";
/// The provider's usage limit, as the reference names it.
pub const USAGE_LIMIT: &str = "Usage limit reached";

/// The time of day of the instant on the person's clock, as `14:05`.
pub fn time_of_day(at: Timestamp) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
        |_| at.as_millis().to_string(),
        |at| {
            at.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%H:%M")
                .to_string()
        },
    )
}

/// What the thread says while its turn waits for the usage limit.
pub fn usage_limit_notice(resume_at: Timestamp) -> String {
    format!(
        "{USAGE_LIMIT}. The turn resumes at {}.",
        time_of_day(resume_at)
    )
}

/// One way to answer a request, as a button of its card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What the answer is: an option of the agent, `allow`, `reject`, `open`, `decline` or
    /// `cancel`.
    pub id: String,
    pub label: String,
}

/// A request as its card in the transcript shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestCard {
    /// The runtime's key of the request.
    pub key: u64,
    /// "Needs approval" or "Needs input".
    pub kind: &'static str,
    /// What the agent, the server or the tool asks.
    pub text: String,
    pub choices: Vec<Choice>,
}

impl RequestCard {
    /// The card of the open request.
    pub fn new(open: &OpenRequest) -> Self {
        let choice = |id: &str, label: &str| Choice {
            id: id.to_owned(),
            label: label.to_owned(),
        };
        let question = |mode: &ElicitationMode| match mode {
            ElicitationMode::Url { .. } => {
                vec![choice("open", "Open"), choice("decline", "Decline")]
            }
            // A form waits for its fields, which the card does not ask yet.
            ElicitationMode::Form { .. } => {
                vec![choice("decline", "Decline"), choice("cancel", "Cancel")]
            }
        };
        let (kind, text, choices) = match &open.request {
            PersonRequest::Permission(prompt) => {
                let request = prompt.request();
                let text = request.description.as_ref().map_or_else(
                    || request.title.clone(),
                    |description| format!("{}: {description}", request.title),
                );
                let choices = request
                    .options
                    .iter()
                    .map(|option| choice(&option.option_id, &option.name))
                    .collect();
                (NEEDS_APPROVAL, text, choices)
            }
            PersonRequest::Confirmation(prompt) => (
                NEEDS_APPROVAL,
                prompt.question().to_owned(),
                vec![choice("allow", "Allow Once"), choice("reject", "Reject")],
            ),
            PersonRequest::Elicitation(prompt) => (
                NEEDS_INPUT,
                prompt.request().message.clone(),
                question(&prompt.request().mode),
            ),
            PersonRequest::McpElicitation(prompt) => (
                NEEDS_INPUT,
                format!("{}: {}", prompt.server(), prompt.message()),
                question(prompt.mode()),
            ),
            _ => (NEEDS_INPUT, String::new(), Vec::new()),
        };
        Self {
            key: open.key.get(),
            kind,
            text,
            choices,
        }
    }
}
