//! The local Inbox (#152, L30): what an event of the instance channel tells the person while she
//! was not looking. Only what is local makes a notification: a request that waits for her, the
//! child thread of a subagent, a fork made by Fork Thread or Start Review (L59), a turn that
//! finished or failed, and the provider's usage limit.
//!
//! The runtime keeps every notification but the requests in the database, unread, before it tells
//! the instance's readers (L58), so the Inbox shows them again after a restart and loads the older
//! ones a page at a time, as the reference's "Load Older Notifications" does with its server. An
//! open request lives and closes with the process, so its notification stays in memory. The
//! reference's Inbox also brings invitations from its server; a turn the person cancelled makes
//! none.

use tokio::sync::mpsc;
use trama_core::{FailureCategory, ThreadId, Timestamp, TurnId, TurnState};
use trama_db::{DbError, NewNotification, NotificationId, NotificationSubject, StoredNotification};

use crate::instance_events::InstanceEvent;
use crate::open_requests::{OpenRequest, RequestKey};
use crate::runtime::Inner;
use crate::{ForkKind, Runtime, RuntimeError};

/// How many notifications a page of the Inbox brings.
pub const INBOX_PAGE: usize = 50;

/// What a notification of the Inbox is about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InboxSubject {
    /// A permission request or a question of the turn waits for the person.
    Request(OpenRequest),
    /// The agent opened a subagent, which works in this child thread of `parent`.
    SubagentCreated { parent: ThreadId },
    /// The person forked `parent` into this thread, with Fork Thread or Start Review.
    ForkCreated { parent: ThreadId, kind: ForkKind },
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

/// Which notification of the Inbox: one the database keeps, or an open request's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InboxId {
    Stored(NotificationId),
    Request(RequestKey),
}

/// A notification of the Inbox: the thread it opens, its title, when it came and whether the
/// person read it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InboxNotification {
    pub id: InboxId,
    pub thread: ThreadId,
    pub title: Option<String>,
    pub subject: InboxSubject,
    pub at: Timestamp,
    pub read: bool,
}

/// Kept notifications, the newest first, whether older ones remain and how many of all the kept
/// notifications the person has not read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InboxPage {
    pub notifications: Vec<InboxNotification>,
    pub older: bool,
    pub unread: usize,
}

impl From<trama_db::InboxPage> for InboxPage {
    fn from(page: trama_db::InboxPage) -> Self {
        Self {
            notifications: page.notifications.into_iter().map(stored).collect(),
            older: page.older,
            unread: page.unread,
        }
    }
}

fn stored(kept: StoredNotification) -> InboxNotification {
    let subject = match kept.subject {
        NotificationSubject::SubagentCreated { parent } => InboxSubject::SubagentCreated { parent },
        NotificationSubject::ForkCreated { parent, kind } => {
            InboxSubject::ForkCreated { parent, kind }
        }
        NotificationSubject::TurnFinished { turn } => InboxSubject::TurnFinished { turn },
        NotificationSubject::TurnFailed { turn, message } => {
            InboxSubject::TurnFailed { turn, message }
        }
        NotificationSubject::UsageLimit {
            turn,
            resume_at,
            will_resume,
        } => InboxSubject::UsageLimit {
            turn,
            resume_at,
            will_resume,
        },
    };
    InboxNotification {
        id: InboxId::Stored(kept.id),
        thread: kept.thread,
        title: kept.title,
        subject,
        at: kept.at,
        read: kept.read,
    }
}

impl Runtime {
    /// The instance events the local Inbox needs, including requests that were already open.
    pub fn subscribe_inbox(&self) -> mpsc::UnboundedReceiver<InstanceEvent> {
        self.inner
            .events
            .subscribe_inbox(|| self.inner.requests.inbox_events())
    }

    /// The notification of an open request the event tells of. A request that closed in the
    /// meantime, or one of a deleted thread, makes none; the other events' notifications are
    /// already kept, for [`Runtime::inbox_since`].
    pub async fn inbox_notification(
        &self,
        event: &InstanceEvent,
    ) -> Result<Option<InboxNotification>, RuntimeError> {
        let InstanceEvent::RequestOpened { thread, request } = *event else {
            return Ok(None);
        };
        let Some(open) = self.inner.requests.get(thread, request) else {
            return Ok(None);
        };
        let at = self.inner.clock.now();
        self.inner
            .db
            .run(move |db| match db.thread(thread) {
                Ok(record) => Ok(Some(InboxNotification {
                    id: InboxId::Request(request),
                    thread,
                    title: record.title,
                    subject: InboxSubject::Request(open),
                    at,
                    read: false,
                })),
                Err(DbError::NotFound { .. }) => Ok(None),
                Err(error) => Err(error),
            })
            .await
    }

    /// The page of kept notifications older than `before`, or the newest page without it.
    pub async fn inbox_page(
        &self,
        before: Option<NotificationId>,
    ) -> Result<InboxPage, RuntimeError> {
        let size = self.inner.inbox_page;
        let page = self
            .inner
            .db
            .run(move |db| db.inbox_page(before, size))
            .await?;
        Ok(page.into())
    }

    /// Every kept notification newer than `after`, or the newest page without it.
    pub async fn inbox_since(
        &self,
        after: Option<NotificationId>,
    ) -> Result<InboxPage, RuntimeError> {
        let Some(after) = after else {
            return self.inbox_page(None).await;
        };
        let page = self.inner.db.run(move |db| db.inbox_since(after)).await?;
        Ok(page.into())
    }

    /// Refreshes the loaded range after another runtime may have written to the same database.
    pub async fn inbox_loaded_since(
        &self,
        oldest: Option<NotificationId>,
    ) -> Result<InboxPage, RuntimeError> {
        let Some(oldest) = oldest else {
            return self.inbox_page(None).await;
        };
        let page = self
            .inner
            .db
            .run(move |db| db.inbox_loaded_since(oldest))
            .await?;
        Ok(page.into())
    }

    /// Marks the kept notification read.
    pub async fn mark_inbox_read(&self, id: NotificationId) -> Result<usize, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.mark_inbox_notification_read(id))
            .await
    }

    /// Marks every kept notification read ("Mark All As Read").
    pub async fn mark_all_inbox_read(&self) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(trama_db::Db::mark_all_inbox_notifications_read)
            .await
    }
}

/// Keeps the notification the event makes, if it makes one, and then tells the instance's
/// readers: whoever hears the event finds the notification in the database.
pub async fn notify(inner: &Inner, event: InstanceEvent) {
    if let Err(error) = record(inner, &event).await {
        tracing::warn!(%error, "the inbox notification could not be kept");
    }
    inner.events.send(event);
}

/// What the event is about, before the database says more.
enum Candidate {
    Created,
    Ended(TurnId),
    Waiting(TurnId, Timestamp),
}

async fn record(inner: &Inner, event: &InstanceEvent) -> Result<(), RuntimeError> {
    let (thread, candidate) = match *event {
        InstanceEvent::ThreadCreated { thread, .. } => (thread, Candidate::Created),
        InstanceEvent::TurnEnded { thread, turn } => (thread, Candidate::Ended(turn)),
        InstanceEvent::TurnWaiting {
            thread,
            turn,
            resume_at,
        } => (thread, Candidate::Waiting(turn, resume_at)),
        _ => return Ok(()),
    };
    let now = inner.clock.now();
    inner
        .db
        .run(move |db| {
            let record = match db.thread(thread) {
                Ok(record) => record,
                Err(DbError::NotFound { .. }) => return Ok(()),
                Err(error) => return Err(error),
            };
            let made = match candidate {
                Candidate::Created => {
                    let subject = if let Some(parent) = db.subagent_parent(thread)? {
                        Some(NotificationSubject::SubagentCreated { parent })
                    } else {
                        db.fork_origin(thread)?
                            .map(|(parent, kind)| NotificationSubject::ForkCreated { parent, kind })
                    };
                    subject.map(|subject| (subject, record.created_at))
                }
                Candidate::Ended(turn) => {
                    let persisted = db.turn(turn)?;
                    ended(turn, persisted.state)
                        .map(|subject| (subject, persisted.finished_at.unwrap_or(now)))
                }
                Candidate::Waiting(turn, resume_at) => Some((
                    NotificationSubject::UsageLimit {
                        turn,
                        resume_at: Some(resume_at),
                        will_resume: true,
                    },
                    now,
                )),
            };
            if let Some((subject, at)) = made {
                db.add_inbox_notification(&NewNotification {
                    thread,
                    subject,
                    at,
                })?;
            }
            Ok(())
        })
        .await
}

/// What a turn that ended tells the person: nothing when she cancelled it.
fn ended(turn: TurnId, state: TurnState) -> Option<NotificationSubject> {
    match state {
        TurnState::Completed { .. } => Some(NotificationSubject::TurnFinished { turn }),
        TurnState::Failed {
            category: FailureCategory::BillingOrQuota | FailureCategory::RateLimited,
            resume_at,
            ..
        }
        | TurnState::Failed {
            resume_at: resume_at @ Some(_),
            ..
        } => Some(NotificationSubject::UsageLimit {
            turn,
            resume_at,
            will_resume: false,
        }),
        TurnState::Failed { message, .. } => {
            Some(NotificationSubject::TurnFailed { turn, message })
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
