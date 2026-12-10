//! The threads on the default model (L187, L189): the ones the person put there with the "Default"
//! row of the model selector, and the ones born without a model asked. Thinking effort is kept
//! per thread and model, independently of whether the thread follows the default (L190).

use rusqlite::{Transaction, params};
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
    leaves_default: bool,
    remember_effort: bool,
    requested_effort: Option<Effort>,
}

impl ModelChoice {
    /// The model a prompt asked for, which takes the thread off the default.
    pub const fn asked(model: ModelRef) -> Self {
        Self {
            model,
            leaves_default: true,
            remember_effort: false,
            requested_effort: None,
        }
    }

    /// Keeps an explicit level or initializes an unremembered model to its default.
    #[must_use]
    pub const fn with_requested_effort(mut self, effort: Option<Effort>) -> Self {
        self.remember_effort = true;
        self.requested_effort = effort;
        self
    }

    /// Applies the accepted choice in the same transaction as the prompt.
    pub(crate) fn apply(&self, tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
        if self.leaves_default {
            leave_default(tx, thread)?;
        }
        if self.remember_effort {
            remember_effort(
                tx,
                thread,
                &self.model,
                self.requested_effort,
                self.requested_effort.is_none(),
            )?;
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
            remember_effort: false,
            requested_effort: None,
        }
    }
}

impl From<&ModelRef> for ModelChoice {
    fn from(model: &ModelRef) -> Self {
        model.clone().into()
    }
}

/// The thread's model selection mode and its remembered levels (L189, L190).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelPreferences {
    pub follows: bool,
    pub efforts: Vec<ModelRef>,
}

impl ModelPreferences {
    /// The entry for this model. An entry with no level resets an older turn's effort.
    pub fn for_model(&self, provider: &str, model: &str) -> Option<&ModelRef> {
        self.efforts
            .iter()
            .find(|entry| entry.provider_id == provider && entry.model_id == model)
    }
}

/// Puts the thread on the default model in the transaction.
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

fn follows_default(tx: &Transaction<'_>, thread: ThreadId) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM thread_model_defaults WHERE thread_id = ?1)",
        params![thread.as_bytes()],
        |row| row.get(0),
    )?)
}

fn remember_effort(
    tx: &Transaction<'_>,
    thread: ThreadId,
    model: &ModelRef,
    effort: Option<Effort>,
    initialize_only: bool,
) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO thread_model_efforts (thread_id, provider_id, model_id, effort)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (thread_id, provider_id, model_id) DO UPDATE SET effort = excluded.effort
         WHERE NOT ?5",
        params![
            thread.as_bytes(),
            model.provider_id,
            model.model_id,
            effort.map(Effort::as_str),
            initialize_only,
        ],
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
            follows_default(tx, thread)
        })
    }

    /// Reads the selection mode and the remembered levels in one snapshot.
    pub fn model_preferences(&self, thread: ThreadId) -> Result<ModelPreferences, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let follows = follows_default(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT provider_id, model_id, effort
                   FROM thread_model_efforts WHERE thread_id = ?1",
            )?;
            let mut rows = statement.query(params![thread.as_bytes()])?;
            let mut efforts = Vec::new();
            while let Some(row) = rows.next()? {
                let effort: Option<String> = row.get(2)?;
                efforts.push(ModelRef {
                    provider_id: row.get(0)?,
                    model_id: row.get(1)?,
                    effort: effort
                        .as_deref()
                        .map(|level| parse("thread_model_efforts.effort", level))
                        .transpose()?,
                });
            }
            Ok(ModelPreferences { follows, efforts })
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

    /// Remembers the model's level without changing which model the thread uses.
    pub fn set_model_effort(&mut self, thread: ThreadId, model: &ModelRef) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            remember_effort(tx, thread, model, model.effort, false)
        })
    }
}
