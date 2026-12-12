//! A thread's diff base (#207, L199), initialized from `file_pane.default_diff_base`. Older
//! threads can lack a row and start on Branch. With Branch, the branch picked in each checkout
//! has its own row; a checkout without one compares with its default branch.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension as _, params};
use trama_core::{CheckoutId, DiffBase, ThreadId};

use crate::stored::unknown;
use crate::threads::load_thread;
use crate::{Db, DbError};

impl Db {
    /// The base the person chose in the thread's diff, or `None` without a choice.
    pub fn thread_diff_base(&self, thread: ThreadId) -> Result<Option<DiffBase>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let kind: Option<String> = tx
                .query_row(
                    "SELECT kind FROM thread_diff_bases WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(kind) = kind else {
                return Ok(None);
            };
            let branches = picked_branches(tx, thread)?;
            DiffBase::from_parts(&kind, branches)
                .map(Some)
                .map_err(|_| unknown("thread_diff_bases.kind", kind))
        })
    }

    /// Keeps the base the person chose in the thread's diff, in place of the one before.
    pub fn set_thread_diff_base(
        &mut self,
        thread: ThreadId,
        base: &DiffBase,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            store_kind(tx, thread, base)?;
            tx.execute(
                "DELETE FROM thread_diff_base_branches WHERE thread_id = ?1",
                [thread.as_bytes()],
            )?;
            if let DiffBase::Branch { branches } = base {
                let mut insert = tx.prepare(
                    "INSERT INTO thread_diff_base_branches (thread_id, checkout_id, branch)
                     VALUES (?1, ?2, ?3)",
                )?;
                for (checkout, branch) in branches {
                    insert.execute(params![thread.as_bytes(), checkout.as_bytes(), branch])?;
                }
            }
            Ok(())
        })
    }
}

pub fn store_kind(
    tx: &rusqlite::Transaction<'_>,
    thread: ThreadId,
    base: &DiffBase,
) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO thread_diff_bases (thread_id, kind) VALUES (?1, ?2)
         ON CONFLICT (thread_id) DO UPDATE SET kind = excluded.kind",
        params![thread.as_bytes(), base.kind_text()],
    )?;
    Ok(())
}

fn picked_branches(
    tx: &rusqlite::Transaction<'_>,
    thread: ThreadId,
) -> Result<BTreeMap<CheckoutId, String>, DbError> {
    let mut statement = tx.prepare(
        "SELECT checkout_id, branch FROM thread_diff_base_branches WHERE thread_id = ?1",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (checkout, branch) = row?;
        Ok((CheckoutId::from_bytes(&checkout)?, branch))
    })
    .collect()
}
