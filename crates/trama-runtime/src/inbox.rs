//! The local Inbox (#152, L30): what an event of the instance channel tells the person while she
//! was not looking. Only what is local makes a notification: a request that waits for her, the
//! child thread of a subagent, a turn that finished or failed, and the provider's usage limit.
//!
//! The reference's Inbox also brings invitations and forks from its server; a fork here is made
//! by the person herself, so it makes none, and neither does a turn she cancelled.

use trama_core::{FailureCategory, ThreadId, Timestamp, TurnId, TurnState};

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
    /// The provider's usage limit stopped the turn. With `resume_at`, the turn resumes alone
    /// then; without it, the turn failed.
    UsageLimit {
        turn: TurnId,
        resume_at: Option<Timestamp>,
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
                let Some(open) = self
                    .open_requests(thread)
                    .into_iter()
                    .find(|open| open.key == key)
                else {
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
                let Ok(record) = db.thread(thread) else {
                    return Ok(None);
                };
                let subject = match candidate {
                    Candidate::Request(_) => open.map(InboxSubject::Request),
                    Candidate::Created => {
                        let kind = db.thread_state(thread)?.child_kind;
                        let parent = db
                            .child_links(record.workspace_id)?
                            .into_iter()
                            .find(|link| link.thread_id == thread)
                            .map(|link| link.parent_id);
                        match (kind, parent) {
                            (Some(trama_db::ChildKind::Subagent), Some(parent)) => {
                                Some(InboxSubject::SubagentCreated { parent })
                            }
                            _ => None,
                        }
                    }
                    Candidate::Ended(turn) => ended(turn, db.turn(turn)?.state),
                    Candidate::Waiting(turn, resume_at) => Some(InboxSubject::UsageLimit {
                        turn,
                        resume_at: Some(resume_at),
                    }),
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
            category: FailureCategory::BillingOrQuota,
            resume_at,
            ..
        }
        | TurnState::Failed {
            resume_at: resume_at @ Some(_),
            ..
        } => Some(InboxSubject::UsageLimit { turn, resume_at }),
        TurnState::Failed { message, .. } => Some(InboxSubject::TurnFailed { turn, message }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(category: FailureCategory, resume_at: Option<Timestamp>) -> TurnState {
        TurnState::Failed {
            category,
            message: "out of credit".to_owned(),
            resume_at,
        }
    }

    #[test]
    fn a_turn_that_failed_on_the_quota_tells_the_usage_limit() {
        let turn = TurnId::new();
        let at = Timestamp::from_millis(5_000);

        assert_eq!(
            ended(turn, failed(FailureCategory::BillingOrQuota, None)),
            Some(InboxSubject::UsageLimit {
                turn,
                resume_at: None
            })
        );
        assert_eq!(
            ended(turn, failed(FailureCategory::RateLimited, Some(at))),
            Some(InboxSubject::UsageLimit {
                turn,
                resume_at: Some(at)
            })
        );
        assert_eq!(
            ended(turn, failed(FailureCategory::Overloaded, None)),
            Some(InboxSubject::TurnFailed {
                turn,
                message: "out of credit".to_owned()
            })
        );
        assert_eq!(ended(turn, TurnState::Cancelled), None);
    }
}
