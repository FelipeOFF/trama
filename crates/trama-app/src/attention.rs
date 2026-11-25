//! What needs the person (L18, #138), in the words of the reference: a turn waiting for input,
//! the usage limit and the time the turn resumes alone, and the cards of the requests.

use trama_core::Timestamp;
use trama_runtime::elicitation_form::{Field, fields};
use trama_runtime::{ElicitationMode, OpenRequest, PermissionSubject, PersonRequest};
use url::Url;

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
    /// The destination or command the person is being asked to approve.
    pub details: Vec<String>,
    pub form: Option<Vec<Field>>,
    pub choices: Vec<Choice>,
}

/// The destination must be a web page. It is shown in the card before the person opens it.
pub(crate) fn web_page(mode: &ElicitationMode) -> Option<Url> {
    let ElicitationMode::Url { url, .. } = mode else {
        return None;
    };
    let page = Url::parse(url).ok()?;
    (matches!(page.scheme(), "https" | "http") && page.has_host()).then_some(page)
}

fn choice(id: &str, label: &str) -> Choice {
    Choice {
        id: id.to_owned(),
        label: label.to_owned(),
    }
}

impl RequestCard {
    /// The card of the open request.
    pub fn new(open: &OpenRequest) -> Self {
        let mut card = Self {
            key: open.key.get(),
            kind: NEEDS_INPUT,
            text: String::new(),
            details: Vec::new(),
            form: None,
            choices: Vec::new(),
        };
        match &open.request {
            PersonRequest::Permission(prompt) => {
                let request = prompt.request();
                card.kind = NEEDS_APPROVAL;
                card.text.clone_from(&request.title);
                card.details.extend(request.description.iter().cloned());
                if let Some(PermissionSubject::Command { command, cwd, .. }) = &request.subject {
                    card.details.push(format!("$ {command}"));
                    card.details.push(cwd.display().to_string());
                }
                card.choices = request
                    .options
                    .iter()
                    .map(|option| choice(&option.option_id, &option.name))
                    .collect();
            }
            PersonRequest::Confirmation(prompt) => {
                card.kind = NEEDS_APPROVAL;
                prompt.question_in_english().clone_into(&mut card.text);
                card.choices = vec![choice("allow", "Allow Once"), choice("reject", "Reject")];
            }
            PersonRequest::Elicitation(prompt) => {
                card.text.clone_from(&prompt.request().message);
                card.question(&prompt.request().mode);
            }
            PersonRequest::McpElicitation(prompt) => {
                card.text = format!("{}: {}", prompt.server(), prompt.message());
                card.question(prompt.mode());
            }
            _ => {}
        }
        card
    }

    fn question(&mut self, mode: &ElicitationMode) {
        match mode {
            ElicitationMode::Url { .. } => {
                if let Some(page) = web_page(mode) {
                    self.details.push(page.origin().ascii_serialization());
                    self.choices.push(choice("open", "Open"));
                } else {
                    self.details
                        .push("The link is not a valid web address.".to_owned());
                }
            }
            ElicitationMode::Form { schema } => {
                self.form = Some(fields(schema));
                self.choices.push(choice("submit", "Submit"));
                self.choices.push(choice("cancel", "Cancel"));
            }
        }
        self.choices.push(choice("decline", "Decline"));
    }
}
