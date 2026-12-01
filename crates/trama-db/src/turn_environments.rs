//! Os ambientes de cada turno (R04, R09, R15 e J48): os citados no prompt que abriu o turno, o
//! principal, as linhas de divergência da conferência e o bloco de ambientes que o turno mandou ao
//! modelo; e o ambiente onde cada tool call rodou.
//!
//! O banco só guarda: quem decide o principal, o bloco e onde a tool roda é o runtime.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{QueuedId, ThreadId, TurnId};

use crate::stored::unknown;
use crate::threads::load_thread;
use crate::turns::load_turn;
use crate::{Db, DbError};

/// O que um turno gravou dos ambientes dele.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnEnvironments {
    /// Os nomes dos ambientes citados, na ordem em que aparecem, sem o `@`.
    pub environments: Vec<String>,
    /// O nome do ambiente principal, sem o `@`.
    pub principal: String,
    /// As linhas de divergência de branch ou de commit da conferência antes do turno.
    pub divergences: Vec<String>,
    /// O bloco de ambientes que vale no turno, mandado agora ou num turno anterior; `None` antes
    /// de o turno o decidir.
    pub block: Option<String>,
}

impl Db {
    /// Grava os ambientes do turno, no lugar dos que ele já tinha.
    pub fn record_turn_environments(
        &mut self,
        turn: TurnId,
        record: &TurnEnvironments,
    ) -> Result<(), DbError> {
        self.write(|tx, _| record_in(tx, turn, record))
    }

    /// Grava os ambientes que o prompt na fila cita, para o turno que a fila abrir com ele.
    pub fn record_queued_environments(
        &mut self,
        queued: QueuedId,
        record: &TurnEnvironments,
    ) -> Result<(), DbError> {
        self.write(|tx, _| record_queued_prompt(tx, queued, record))
    }

    /// Os ambientes que o turno gravou, se gravou.
    pub fn turn_environments(&self, turn: TurnId) -> Result<Option<TurnEnvironments>, DbError> {
        self.read(|tx| {
            load_turn(tx, turn)?;
            let row = tx
                .query_row(
                    "SELECT environments, principal, divergences, block
                     FROM turn_environments WHERE turn_id = ?1",
                    [turn.as_bytes()],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<String>>(3)?,
                        ))
                    },
                )
                .optional()?;
            row.map(|(environments, principal, divergences, block)| {
                Ok(TurnEnvironments {
                    environments: parsed("environments", &environments)?,
                    principal,
                    divergences: parsed("divergences", &divergences)?,
                    block,
                })
            })
            .transpose()
        })
    }

    /// O bloco de ambientes que valia antes do turno: o do último turno anterior da thread que
    /// decidiu um.
    pub fn previous_environment_block(&self, turn: TurnId) -> Result<Option<String>, DbError> {
        self.read(|tx| {
            let current = load_turn(tx, turn)?;
            Ok(tx
                .query_row(
                    "SELECT e.block FROM turn_environments e JOIN turns t ON t.id = e.turn_id
                     WHERE e.thread_id = ?1 AND t.turn_index < ?2 AND e.block IS NOT NULL
                     ORDER BY t.turn_index DESC LIMIT 1",
                    params![current.thread_id.as_bytes(), current.index],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// Grava em qual ambiente a tool call `tool_use_id` do turno rodou.
    pub fn record_tool_environment(
        &mut self,
        turn: TurnId,
        tool_use_id: &str,
        environment: &str,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            let thread = load_turn(tx, turn)?.thread_id;
            tx.execute(
                "INSERT INTO tool_environments (turn_id, thread_id, tool_use_id, environment)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (turn_id, tool_use_id) DO UPDATE SET
                     environment = excluded.environment",
                params![turn.as_bytes(), thread.as_bytes(), tool_use_id, environment],
            )?;
            Ok(())
        })
    }

    /// O ambiente de cada tool call da thread, pelo `tool_use_id`.
    pub fn tool_environments(&self, thread: ThreadId) -> Result<BTreeMap<String, String>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT tool_use_id, environment FROM tool_environments WHERE thread_id = ?1",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

pub fn record_queued_prompt(
    tx: &Transaction<'_>,
    queued: QueuedId,
    record: &TurnEnvironments,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE queued_messages SET environments = ?2, principal = ?3, divergences = ?4
         WHERE id = ?1",
        params![
            queued.as_bytes(),
            json(&record.environments)?,
            record.principal,
            json(&record.divergences)?
        ],
    )?;
    Ok(())
}

/// Grava os ambientes do turno na transação, no lugar dos que ele já tinha.
fn record_in(tx: &Transaction<'_>, turn: TurnId, record: &TurnEnvironments) -> Result<(), DbError> {
    let environments = json(&record.environments)?;
    let divergences = json(&record.divergences)?;
    let thread = load_turn(tx, turn)?.thread_id;
    tx.execute(
        "INSERT INTO turn_environments
             (turn_id, thread_id, environments, principal, divergences, block)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (turn_id) DO UPDATE SET
             environments = excluded.environments,
             principal = excluded.principal,
             divergences = excluded.divergences,
             block = excluded.block",
        params![
            turn.as_bytes(),
            thread.as_bytes(),
            environments,
            record.principal,
            divergences,
            record.block
        ],
    )?;
    Ok(())
}

/// Os ambientes que as mensagens na fila da thread citam, juntos: os citados na ordem da fila, sem
/// repetir, o principal da primeira que cita um, e as divergências de todas. `None` quando nenhuma
/// cita.
pub fn queued_environments(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<Option<TurnEnvironments>, DbError> {
    let mut statement = tx.prepare(
        "SELECT environments, principal, divergences FROM queued_messages
         WHERE thread_id = ?1 AND principal IS NOT NULL ORDER BY seq",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut joined: Option<TurnEnvironments> = None;
    for row in rows {
        let (environments, principal, divergences) = row?;
        let record = joined.get_or_insert_with(|| TurnEnvironments {
            principal,
            ..TurnEnvironments::default()
        });
        for name in parsed("queued_messages.environments", &environments)? {
            if !record.environments.contains(&name) {
                record.environments.push(name);
            }
        }
        for line in parsed("queued_messages.divergences", &divergences)? {
            if !record.divergences.contains(&line) {
                record.divergences.push(line);
            }
        }
    }
    Ok(joined)
}

/// Grava como os ambientes do turno os que a fila que o abriu citava.
pub fn record_queued_in(
    tx: &Transaction<'_>,
    turn: TurnId,
    record: Option<&TurnEnvironments>,
) -> Result<(), DbError> {
    if let Some(record) = record {
        record_in(tx, turn, record)?;
    }
    Ok(())
}

fn json(values: &[String]) -> Result<String, DbError> {
    serde_json::to_string(values).map_err(|error| unknown("environments", error))
}

fn parsed(column: &'static str, text: &str) -> Result<Vec<String>, DbError> {
    serde_json::from_str(text).map_err(|_| unknown(column, text))
}
