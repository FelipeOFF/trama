//! The threads on the default model (L187, L189): the ones the person put there with the "Default"
//! row of the model selector, and the ones born without a model asked. Each keeps the thinking
//! effort it chose on the default (L190).

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{Effort, LeaseOwnerId, ModelRef, MutationVersion, ThreadId, TurnId};

use crate::stored::parse;
use crate::threads::{claim_version, load_thread};
use crate::{Db, DbError};

/// The model of a prompt's turn and whether the prompt asked for it (L189).
///
/// A requested model takes the thread off the default in the write that accepts the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: ModelRef,
    /// Whether the write takes the thread off the default model.
    pub leaves_default: bool,
}

impl ModelChoice {
    /// The model a prompt asked for, which takes the thread off the default.
    pub const fn asked(model: ModelRef) -> Self {
        Self {
            model,
            leaves_default: true,
        }
    }

    /// Takes the thread off the default model, when the choice asks it, in the write's
    /// transaction.
    pub(crate) fn apply(&self, tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
        if self.leaves_default {
            leave_default(tx, thread)?;
        }
        Ok(())
    }
}

impl From<ModelRef> for ModelChoice {
    /// A model the prompt did not ask for: the thread's own or the default's.
    fn from(model: ModelRef) -> Self {
        Self {
            model,
            leaves_default: false,
        }
    }
}

impl From<&ModelRef> for ModelChoice {
    fn from(model: &ModelRef) -> Self {
        model.clone().into()
    }
}

/// How a thread runs on the default model (L187, L190).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModelDefault {
    /// The thinking effort the thread chose on the default; `None` is the model's default.
    pub effort: Option<Effort>,
}

/// Puts the thread on the default model in the transaction, keeping the effort it chose there.
pub fn follow_default(tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO thread_model_defaults (thread_id) VALUES (?1)
         ON CONFLICT (thread_id) DO NOTHING",
        params![thread.as_bytes()],
    )?;
    Ok(())
}

/// Takes the thread off the default model in the transaction.
pub fn leave_default(tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
    tx.execute(
        "DELETE FROM thread_model_defaults WHERE thread_id = ?1",
        params![thread.as_bytes()],
    )?;
    Ok(())
}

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

    /// How the thread runs on the default model, or `None` when it is not on it.
    pub fn model_default(&self, thread: ThreadId) -> Result<Option<ModelDefault>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let effort: Option<Option<String>> = tx
                .query_row(
                    "SELECT efforts.effort FROM thread_model_defaults defaults
                     LEFT JOIN thread_model_default_efforts efforts USING (thread_id)
                     WHERE defaults.thread_id = ?1",
                    params![thread.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            effort
                .map(|effort| {
                    Ok(ModelDefault {
                        effort: effort
                            .as_deref()
                            .map(|effort| parse("thread_model_defaults.effort", effort))
                            .transpose()?,
                    })
                })
                .transpose()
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
                follow_default(tx, thread)
            } else {
                leave_default(tx, thread)
            }
        })
    }

    /// Keeps the thinking effort of the thread on the default model (L190), putting the thread on
    /// the default if it is not: the choice of a level does not take it off. `None` is the
    /// default effort of the model the default resolves to.
    pub fn set_default_model_effort(
        &mut self,
        thread: ThreadId,
        effort: Option<Effort>,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            follow_default(tx, thread)?;
            match effort {
                Some(effort) => tx.execute(
                    "INSERT INTO thread_model_default_efforts (thread_id, effort) VALUES (?1, ?2)
                     ON CONFLICT (thread_id) DO UPDATE SET effort = excluded.effort",
                    params![thread.as_bytes(), effort.as_str()],
                )?,
                None => tx.execute(
                    "DELETE FROM thread_model_default_efforts WHERE thread_id = ?1",
                    params![thread.as_bytes()],
                )?,
            };
            Ok(())
        })
    }
}
