//! The threads on the default model (L187), which the person put there with the "Default" row of
//! the model selector.

use rusqlite::params;
use trama_core::{LeaseOwnerId, ModelRef, MutationVersion, ThreadId, TurnId};

use crate::threads::{claim_version, load_thread};
use crate::{Db, DbError};

impl Db {
    /// Records the resolved model of a pending turn while its executor still owns it.
    pub fn set_pending_turn_model(
        &mut self,
        (thread, turn): (ThreadId, TurnId),
        owner: LeaseOwnerId,
        expected: MutationVersion,
        model: &ModelRef,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let updated = tx.execute(
                "UPDATE turns SET provider_id = ?4, model_id = ?5, model_effort = ?6
                 WHERE thread_id = ?1 AND id = ?2 AND lease_owner = ?3 AND state = 'pending'",
                params![
                    thread.as_bytes(),
                    turn.as_bytes(),
                    owner.as_bytes(),
                    model.provider_id,
                    model.model_id,
                    model.effort.map(trama_core::Effort::as_str),
                ],
            )?;
            if updated == 0 {
                return Err(DbError::LeaseLost {
                    turn: turn.to_string(),
                });
            }
            claim_version(tx, thread, expected, clock.now())?;
            Ok(())
        })
    }

    /// Whether the thread runs on the default model (L187), which a turn without a model asked
    /// takes in place of the model of the thread's last turn.
    pub fn model_follows_default(&self, thread: ThreadId) -> Result<bool, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            Ok(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM thread_model_defaults WHERE thread_id = ?1)",
                params![thread.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// Puts the thread on the default model, or takes it off.
    pub fn set_model_follows_default(
        &mut self,
        thread: ThreadId,
        follows: bool,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            if follows {
                tx.execute(
                    "INSERT INTO thread_model_defaults (thread_id) VALUES (?1)
                     ON CONFLICT (thread_id) DO NOTHING",
                    params![thread.as_bytes()],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM thread_model_defaults WHERE thread_id = ?1",
                    params![thread.as_bytes()],
                )?;
            }
            Ok(())
        })
    }
}
