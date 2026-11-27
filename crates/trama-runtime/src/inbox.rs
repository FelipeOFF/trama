//! The local Inbox (#152, L30): what an event of the instance channel tells the person while she
//! was not looking. Only what is local makes a notification: a request that waits for her, the
//! child thread of a subagent, a turn that finished or failed, and the provider's usage limit.
//!
//! The reference's Inbox also brings invitations and forks from its server; a fork here is made
//! by the person herself, so it makes none, and neither does a turn she cancelled.

use tokio::sync::mpsc;
use trama_core::{FailureCategory, ThreadId, Timestamp, TurnId, TurnState};
use trama_db::DbError;

use crate::instance_events::InstanceEvent;
use crate::open_requests::OpenRequest;
use crate::{Runtime, RuntimeError};

/// What a notification of the Inbox is about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InboxSubject {
    /// A permission request or a question of the turn waits for the person.
    Request(OpenRequest),
    /// The agent opened a subagent, which works in this child thread of `parent`.
    SubagentCreated { parent: ThreadId },
    /// A turn of the thread finished.
    TurnFinished { turn: TurnId },
    /// A turn of the thread failed, with the message of the failure.
    TurnFailed { turn: TurnId, message: String },
    /// The provider's usage limit stopped the turn. The reset time can be known even if it failed.
    UsageLimit {
        turn: TurnId,
        resume_at: Option<Timestamp>,
        will_resume: bool,
    },
}

/// A notification of the Inbox: the thread it opens, its title then and when it came.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InboxNotification {
    pub thread: ThreadId,
    pub title: Option<String>,
    pub subject: InboxSubject,
    pub at: Timestamp,
}

/// What the event is about, before the database says more.
enum Candidate {
    Request(crate::RequestKey),
    Created,
    Ended(TurnId),
    Waiting(TurnId, Timestamp),
}

impl Runtime {
    /// The instance events the local Inbox needs, including requests that were already open.
    pub fn subscribe_inbox(&self) -> mpsc::UnboundedReceiver<InstanceEvent> {
        self.inner
            .events
            .subscribe_inbox(|| self.inner.requests.inbox_events())
    }

    /// The notification of the Inbox that the event of the instance channel makes, if it makes
    /// one. A request that closed in the meantime, or a thread deleted since, makes none.
    pub async fn inbox_notification(
        &self,
        event: &InstanceEvent,
    ) -> Result<Option<InboxNotification>, RuntimeError> {
        let (thread, candidate) = match *event {
            InstanceEvent::RequestOpened { thread, request } => {
                (thread, Candidate::Request(request))
            }
            InstanceEvent::ThreadCreated { thread, .. } => (thread, Candidate::Created),
            InstanceEvent::TurnEnded { thread, turn } => (thread, Candidate::Ended(turn)),
            InstanceEvent::TurnWaiting {
                thread,
                turn,
                resume_at,
            } => (thread, Candidate::Waiting(turn, resume_at)),
            _ => return Ok(None),
        };
        let open = match candidate {
            Candidate::Request(key) => {
                let Some(open) = self.inner.requests.get(thread, key) else {
                    return Ok(None);
                };
                Some(open)
            }
            _ => None,
        };
        let at = self.inner.clock.now();
        self.inner
            .db
            .run(move |db| {
                let record = match db.thread(thread) {
                    Ok(record) => record,
                    Err(DbError::NotFound { .. }) => return Ok(None),
                    Err(error) => return Err(error),
                };
                let (subject, at) = match candidate {
                    Candidate::Request(_) => (open.map(InboxSubject::Request), at),
                    Candidate::Created => (
                        db.subagent_parent(thread)?
                            .map(|parent| InboxSubject::SubagentCreated { parent }),
                        record.created_at,
                    ),
                    Candidate::Ended(turn) => {
                        let persisted = db.turn(turn)?;
                        (
                            ended(turn, persisted.state),
                            persisted.finished_at.unwrap_or(at),
                        )
                    }
                    Candidate::Waiting(turn, resume_at) => (
                        Some(InboxSubject::UsageLimit {
                            turn,
                            resume_at: Some(resume_at),
                            will_resume: true,
                        }),
                        at,
                    ),
                };
                Ok(subject.map(|subject| InboxNotification {
                    thread,
                    title: record.title,
                    subject,
                    at,
                }))
            })
            .await
    }
}

/// What a turn that ended tells the person: nothing when she cancelled it.
fn ended(turn: TurnId, state: TurnState) -> Option<InboxSubject> {
    match state {
        TurnState::Completed { .. } => Some(InboxSubject::TurnFinished { turn }),
        TurnState::Failed {
            category: FailureCategory::BillingOrQuota | FailureCategory::RateLimited,
            resume_at,
            ..
        }
        | TurnState::Failed {
            resume_at: resume_at @ Some(_),
            ..
        } => Some(InboxSubject::UsageLimit {
            turn,
            resume_at,
            will_resume: false,
        }),
        TurnState::Failed { message, .. } => Some(InboxSubject::TurnFailed { turn, message }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
