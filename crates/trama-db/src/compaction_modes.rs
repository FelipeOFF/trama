//! The compaction modes of a thread (#180): whether it compacts by itself at the trigger
//! ("Automatic Compaction") and whether it compacts by trimming old tool results ("Soft
//! Compaction"). A mode the thread never changed is `None`, and the settings give it.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::ThreadId;

use crate::threads::load_thread;
use crate::{Db, DbError};

/// One of the compaction modes of a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionMode {
    /// "Automatic Compaction": the thread compacts by itself at the trigger.
    Automatic,
    /// "Soft Compaction": the thread compacts by trimming old tool results.
    Soft,
}

/// The modes the thread chose, each `None` while the settings decide it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactionModes {
    pub automatic: Option<bool>,
    pub soft: Option<bool>,
}

impl Db {
    /// The modes of the thread; a thread that never chose one has none.
    pub fn compaction_modes(&self, thread: ThreadId) -> Result<CompactionModes, DbError> {
        self.read(|tx| modes_in(tx, thread))
    }

    /// Turns the mode of the thread around, from `default` when the thread never chose it, in one
    /// transaction, so two processes that toggle it at once both count; returns the new modes.
    pub fn toggle_compaction_mode(
        &mut self,
        thread: ThreadId,
        mode: CompactionMode,
        default: bool,
    ) -> Result<CompactionModes, DbError> {
        self.write(|tx, _| {
            let mut modes = modes_in(tx, thread)?;
            let current = match mode {
                CompactionMode::Automatic => &mut modes.automatic,
                CompactionMode::Soft => &mut modes.soft,
            };
            *current = Some(!current.unwrap_or(default));
            store(tx, thread, modes)?;
            Ok(modes)
        })
    }

    /// Copies the default of the automatic compaction into a thread that was just created
    /// (#181), so a later change of the setting reaches only the threads created after it. A mode
    /// the thread already chose stays.
    pub fn adopt_automatic_compaction(
        &mut self,
        thread: ThreadId,
        automatic: bool,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            tx.execute(
                "INSERT INTO thread_compaction_modes (thread_id, automatic) VALUES (?1, ?2)
                 ON CONFLICT (thread_id) DO UPDATE SET
                     automatic = coalesce(thread_compaction_modes.automatic, excluded.automatic)",
                params![thread.as_bytes(), automatic],
            )?;
            Ok(())
        })
    }

    /// Keeps the modes of the thread, in place of the ones it had.
    pub fn set_compaction_modes(
        &mut self,
        thread: ThreadId,
        modes: CompactionModes,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            store(tx, thread, modes)
        })
    }
}

fn modes_in(tx: &Transaction<'_>, thread: ThreadId) -> Result<CompactionModes, DbError> {
    load_thread(tx, thread)?;
    let modes = tx
        .query_row(
            "SELECT automatic, soft FROM thread_compaction_modes WHERE thread_id = ?1",
            [thread.as_bytes()],
            |row| {
                Ok(CompactionModes {
                    automatic: row.get::<_, Option<bool>>(0)?,
                    soft: row.get::<_, Option<bool>>(1)?,
                })
            },
        )
        .optional()?;
    Ok(modes.unwrap_or_default())
}

fn store(tx: &Transaction<'_>, thread: ThreadId, modes: CompactionModes) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO thread_compaction_modes (thread_id, automatic, soft)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (thread_id) DO UPDATE SET
             automatic = excluded.automatic, soft = excluded.soft",
        params![thread.as_bytes(), modes.automatic, modes.soft],
    )?;
    Ok(())
}
