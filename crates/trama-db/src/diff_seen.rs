//! The files the person marked as seen in a thread's review diff (#207, L149), kept so the marks
//! come back after a restart. A mark names the revision of the file it was made on; the app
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
    /// The path relative to the checkout's root.
    pub path: PathBuf,
    pub revision: String,
}

impl Db {
    /// The files the person marked as seen in the thread's diff.
    pub fn seen_files(&self, thread: ThreadId) -> Result<Vec<SeenFile>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT checkout_id, path, revision FROM diff_seen_files
                 WHERE thread_id = ?1 ORDER BY checkout_id, path",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.map(|row| {
                let (checkout, path, revision) = row?;
                Ok(SeenFile {
                    checkout: CheckoutId::from_bytes(&checkout)?,
                    path: PathBuf::from(path),
                    revision,
                })
            })
            .collect()
        })
    }

    /// Marks the files as seen at their revisions, or as unseen with none, in one transaction.
    pub fn set_seen_files(
        &mut self,
        thread: ThreadId,
        files: &[(CheckoutId, PathBuf, Option<String>)],
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            let mut mark = tx.prepare(
                "INSERT INTO diff_seen_files (thread_id, checkout_id, path, revision)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (thread_id, checkout_id, path) DO UPDATE SET
                     revision = excluded.revision",
            )?;
            let mut unmark = tx.prepare(
                "DELETE FROM diff_seen_files
                 WHERE thread_id = ?1 AND checkout_id = ?2 AND path = ?3",
            )?;
            for (checkout, path, revision) in files {
                let path = crate::workspaces::path_text(path)?;
                match revision {
                    Some(revision) => mark.execute(params![
                        thread.as_bytes(),
                        checkout.as_bytes(),
                        path,
                        revision
                    ])?,
                    None => {
                        unmark.execute(params![thread.as_bytes(), checkout.as_bytes(), path])?
                    }
                };
            }
            Ok(())
        })
    }
}
