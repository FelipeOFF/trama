//! The files the person marked as seen in a thread's review diff (#207, L149), kept so the marks
//! come back after a restart. A mark holds for the base it was made in (L200), keyed by
//! [`trama_core::DiffBase::seen_key`], and names the revision of the file it was made on; the app
//! decides what a revision is, and a file whose revision changed shows as unseen again.

use std::path::PathBuf;

use rusqlite::params;
use trama_core::{CheckoutId, ThreadId};

use crate::threads::load_thread;
use crate::{Db, DbError};

/// A file the person marked as seen, with the revision the mark holds for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenFile {
    pub checkout: CheckoutId,
    /// The key of the base the mark was made in (L200).
    pub base: String,
    /// The path relative to the checkout's root.
    pub path: PathBuf,
    pub revision: String,
}

/// A file to mark as seen at a revision in a base, or as unseen there without one (L200).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenMark {
    pub checkout: CheckoutId,
    /// The key of the base the mark is made in.
    pub base: String,
    /// The path relative to the checkout's root.
    pub path: PathBuf,
    pub revision: Option<String>,
}

impl Db {
    /// The files the person marked as seen in the thread's diff, in every base.
    pub fn seen_files(&self, thread: ThreadId) -> Result<Vec<SeenFile>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT checkout_id, base, path, revision FROM diff_seen_files
                 WHERE thread_id = ?1 ORDER BY checkout_id, base, path",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            rows.map(|row| {
                let (checkout, base, path, revision) = row?;
                Ok(SeenFile {
                    checkout: CheckoutId::from_bytes(&checkout)?,
                    base,
                    path: PathBuf::from(path),
                    revision,
                })
            })
            .collect()
        })
    }

    /// Marks the files as seen at their revisions in their bases, or as unseen there with none,
    /// in one transaction.
    pub fn set_seen_files(&mut self, thread: ThreadId, marks: &[SeenMark]) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            let mut mark = tx.prepare(
                "INSERT INTO diff_seen_files (thread_id, checkout_id, base, path, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (thread_id, checkout_id, base, path) DO UPDATE SET
                     revision = excluded.revision",
            )?;
            let mut unmark = tx.prepare(
                "DELETE FROM diff_seen_files
                 WHERE thread_id = ?1 AND checkout_id = ?2 AND base = ?3 AND path = ?4",
            )?;
            for seen in marks {
                let path = crate::workspaces::path_text(&seen.path)?;
                match &seen.revision {
                    Some(revision) => mark.execute(params![
                        thread.as_bytes(),
                        seen.checkout.as_bytes(),
                        seen.base,
                        path,
                        revision
                    ])?,
                    None => unmark.execute(params![
                        thread.as_bytes(),
                        seen.checkout.as_bytes(),
                        seen.base,
                        path
                    ])?,
                };
            }
            Ok(())
        })
    }
}
