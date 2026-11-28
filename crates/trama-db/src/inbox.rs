//! The local Inbox's notifications (#152, L58): what the runtime told the person about a thread,
//! kept with whether she read it, so the Inbox shows them again after a restart and loads the
//! older ones a page at a time, as the reference's "Load Older Notifications".

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{ThreadId, Timestamp, TurnId};

use crate::{Db, DbError, ForkKind};

/// Which notification of the Inbox. A later notification has a greater id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotificationId(i64);

impl NotificationId {
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// What a kept notification is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationSubject {
    /// The agent opened a subagent, which works in this child thread of `parent`.
    SubagentCreated {
        parent: ThreadId,
    },
    /// The person forked `parent` into this thread, with Fork Thread or Start Review (L59).
    ForkCreated {
        parent: ThreadId,
        kind: ForkKind,
    },
    TurnFinished {
        turn: TurnId,
    },
    TurnFailed {
        turn: TurnId,
        message: String,
    },
    /// The provider's usage limit stopped the turn, which resumes alone at `resume_at` when
    /// `will_resume`.
    UsageLimit {
        turn: TurnId,
        resume_at: Option<Timestamp>,
        will_resume: bool,
    },
}

/// A notification to keep: the thread it opens, what it is about and when it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNotification {
    pub thread: ThreadId,
    pub subject: NotificationSubject,
    pub at: Timestamp,
}

/// A kept notification, with the thread's title now and whether the person read it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredNotification {
    pub id: NotificationId,
    pub thread: ThreadId,
    pub title: Option<String>,
    pub subject: NotificationSubject,
    pub at: Timestamp,
    pub read: bool,
}

/// A page of notifications, the newest first, whether older ones remain and how many of all the
/// notifications the person has not read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InboxPage {
    pub notifications: Vec<StoredNotification>,
    pub older: bool,
    pub unread: usize,
}

const SELECT: &str = "SELECT n.id, n.thread_id, t.title, n.kind, n.parent_thread_id, n.fork_kind,
            n.turn_id, n.message, n.resume_at, n.will_resume, n.created_at, n.read_at
     FROM inbox_notifications n JOIN threads t ON t.id = n.thread_id";

type Row = (
    i64,
    Vec<u8>,
    Option<String>,
    String,
    Option<Vec<u8>>,
    Option<String>,
    Option<Vec<u8>>,
    Option<String>,
    Option<i64>,
    bool,
    i64,
    Option<i64>,
);

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
    ))
}

fn into_notification(row: Row) -> Result<StoredNotification, DbError> {
    let (
        id,
        thread,
        title,
        kind,
        parent,
        fork_kind,
        turn,
        message,
        resume_at,
        will_resume,
        at,
        read,
    ) = row;
    let missing = |column: &'static str| crate::stored::unknown(column, "NULL");
    let parent = || -> Result<ThreadId, DbError> {
        Ok(ThreadId::from_bytes(
            parent
                .as_deref()
                .ok_or_else(|| missing("parent_thread_id"))?,
        )?)
    };
    let turn = || -> Result<TurnId, DbError> {
        Ok(TurnId::from_bytes(
            turn.as_deref().ok_or_else(|| missing("turn_id"))?,
        )?)
    };
    let subject = match kind.as_str() {
        "subagent_created" => NotificationSubject::SubagentCreated { parent: parent()? },
        "fork_created" => NotificationSubject::ForkCreated {
            parent: parent()?,
            kind: ForkKind::parse(fork_kind.as_deref().unwrap_or_default())?,
        },
        "turn_finished" => NotificationSubject::TurnFinished { turn: turn()? },
        "turn_failed" => NotificationSubject::TurnFailed {
            turn: turn()?,
            message: message.unwrap_or_default(),
        },
        "usage_limit" => NotificationSubject::UsageLimit {
            turn: turn()?,
            resume_at: resume_at.map(Timestamp::from_millis),
            will_resume,
        },
        other => return Err(crate::stored::unknown("inbox_notifications.kind", other)),
    };
    Ok(StoredNotification {
        id: NotificationId(id),
        thread: ThreadId::from_bytes(&thread)?,
        title,
        subject,
        at: Timestamp::from_millis(at),
        read: read.is_some(),
    })
}

fn select(
    tx: &Transaction<'_>,
    query: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<StoredNotification>, DbError> {
    let mut statement = tx.prepare_cached(&format!("{SELECT} {query}"))?;
    let rows = statement.query_map(params, read_row)?;
    rows.map(|row| into_notification(row?)).collect()
}

fn unread(tx: &Transaction<'_>) -> Result<usize, DbError> {
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM inbox_notifications WHERE read_at IS NULL",
        [],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or_default())
}

impl Db {
    /// Keeps the notification, unread, if its thread still exists.
    pub fn add_inbox_notification(
        &mut self,
        new: &NewNotification,
    ) -> Result<Option<NotificationId>, DbError> {
        let (kind, parent, fork_kind, turn, message, resume_at, will_resume) = match &new.subject {
            NotificationSubject::SubagentCreated { parent } => (
                "subagent_created",
                Some(*parent),
                None,
                None,
                None,
                None,
                false,
            ),
            NotificationSubject::ForkCreated { parent, kind } => (
                "fork_created",
                Some(*parent),
                Some(kind.as_str()),
                None,
                None,
                None,
                false,
            ),
            NotificationSubject::TurnFinished { turn } => {
                ("turn_finished", None, None, Some(*turn), None, None, false)
            }
            NotificationSubject::TurnFailed { turn, message } => (
                "turn_failed",
                None,
                None,
                Some(*turn),
                Some(message.as_str()),
                None,
                false,
            ),
            NotificationSubject::UsageLimit {
                turn,
                resume_at,
                will_resume,
            } => (
                "usage_limit",
                None,
                None,
                Some(*turn),
                None,
                resume_at.map(Timestamp::as_millis),
                *will_resume,
            ),
        };
        self.write(|tx, _| {
            let id = tx
                .query_row(
                    "INSERT INTO inbox_notifications (thread_id, kind, parent_thread_id, fork_kind,
                     turn_id, message, resume_at, will_resume, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
                     WHERE EXISTS (SELECT 1 FROM threads WHERE id = ?1)
                     RETURNING id",
                    params![
                        new.thread.as_bytes(),
                        kind,
                        parent.as_ref().map(ThreadId::as_bytes),
                        fork_kind,
                        turn.as_ref().map(TurnId::as_bytes),
                        message,
                        resume_at,
                        will_resume,
                        new.at.as_millis(),
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(id.map(NotificationId))
        })
    }

    /// The page of notifications older than `before`, or the newest page without it.
    pub fn inbox_page(
        &self,
        before: Option<NotificationId>,
        size: usize,
    ) -> Result<InboxPage, DbError> {
        let limit = i64::try_from(size).unwrap_or(i64::MAX).saturating_add(1);
        self.read(|tx| {
            let mut notifications = if let Some(before) = before {
                select(
                    tx,
                    "WHERE n.id < ?1 ORDER BY n.id DESC LIMIT ?2",
                    params![before.get(), limit],
                )?
            } else {
                select(tx, "ORDER BY n.id DESC LIMIT ?1", [limit])?
            };
            let older = notifications.len() > size;
            notifications.truncate(size);
            Ok(InboxPage {
                notifications,
                older,
                unread: unread(tx)?,
            })
        })
    }

    /// Every notification newer than `after`, the newest first, with the count of unread.
    pub fn inbox_since(&self, after: NotificationId) -> Result<InboxPage, DbError> {
        self.read(|tx| {
            Ok(InboxPage {
                notifications: select(tx, "WHERE n.id > ?1 ORDER BY n.id DESC", [after.get()])?,
                older: false,
                unread: unread(tx)?,
            })
        })
    }

    /// Refreshes the loaded range, including additions, read changes and deletions.
    pub fn inbox_loaded_since(&self, oldest: NotificationId) -> Result<InboxPage, DbError> {
        self.read(|tx| {
            let oldest = oldest.get();
            Ok(InboxPage {
                notifications: select(tx, "WHERE n.id >= ?1 ORDER BY n.id DESC", [oldest])?,
                older: tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM inbox_notifications WHERE id < ?1)",
                    [oldest],
                    |row| row.get(0),
                )?,
                unread: unread(tx)?,
            })
        })
    }

    /// Marks the notification read; one already read keeps its time.
    pub fn mark_inbox_notification_read(&mut self, id: NotificationId) -> Result<usize, DbError> {
        self.write(|tx, clock| {
            tx.execute(
                "UPDATE inbox_notifications SET read_at = ?2 WHERE id = ?1 AND read_at IS NULL",
                params![id.get(), clock.now().as_millis()],
            )?;
            unread(tx)
        })
    }

    /// Marks every notification read ("Mark All As Read"), the ones not loaded too.
    pub fn mark_all_inbox_notifications_read(&mut self) -> Result<(), DbError> {
        self.write(|tx, clock| {
            tx.execute(
                "UPDATE inbox_notifications SET read_at = ?1 WHERE read_at IS NULL",
                [clock.now().as_millis()],
            )?;
            Ok(())
        })
    }
}
