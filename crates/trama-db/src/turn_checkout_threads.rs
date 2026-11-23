//! O que cada turno viu das outras threads do checkout (#127): as raízes das famílias da última
//! conferência e o bloco `<checkout-threads>` que vale no turno.
//!
//! O banco só guarda: quem decide o bloco e quando ele vai é o runtime.

use rusqlite::{OptionalExtension, params};
use trama_core::{ThreadId, TurnId};

use crate::stored::unknown;
use crate::turns::load_turn;
use crate::{Db, DbError};

/// O que um turno gravou das outras threads do checkout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnCheckoutThreads {
    /// As raízes das famílias que a última conferência do turno achou, na ordem do aviso.
    pub threads: Vec<ThreadId>,
    /// O bloco que vale no turno, mandado nele ou num turno anterior; `None` enquanto a thread
    /// nunca mandou um.
    pub block: Option<String>,
}

impl Db {
    /// Grava o que o turno viu, no lugar do que ele tinha.
    pub fn record_turn_checkout_threads(
        &mut self,
        turn: TurnId,
        record: &TurnCheckoutThreads,
    ) -> Result<(), DbError> {
        let ids: Vec<String> = record.threads.iter().map(ToString::to_string).collect();
        let threads =
            serde_json::to_string(&ids).map_err(|error| unknown("turn_checkout_threads", error))?;
        self.write(|tx, _| {
            let thread = load_turn(tx, turn)?.thread_id;
            tx.execute(
                "INSERT INTO turn_checkout_threads (turn_id, thread_id, threads, block)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (turn_id) DO UPDATE SET
                     threads = excluded.threads,
                     block = excluded.block",
                params![turn.as_bytes(), thread.as_bytes(), threads, record.block],
            )?;
            Ok(())
        })
    }

    /// O que o turno gravou das outras threads do checkout, se gravou.
    pub fn turn_checkout_threads(
        &self,
        turn: TurnId,
    ) -> Result<Option<TurnCheckoutThreads>, DbError> {
        self.read(|tx| {
            load_turn(tx, turn)?;
            let row: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT threads, block FROM turn_checkout_threads WHERE turn_id = ?1",
                    [turn.as_bytes()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            row.map(|(threads, block)| {
                let ids: Vec<String> = serde_json::from_str(&threads)
                    .map_err(|_| unknown("turn_checkout_threads.threads", &threads))?;
                let threads = ids
                    .iter()
                    .map(|id| {
                        id.parse()
                            .map_err(|_| unknown("turn_checkout_threads.threads", id))
                    })
                    .collect::<Result<_, _>>()?;
                Ok(TurnCheckoutThreads { threads, block })
            })
            .transpose()
        })
    }

    /// O bloco `<checkout-threads>` que valia antes do turno: o do último turno anterior da thread
    /// que tem um.
    pub fn previous_checkout_block(&self, turn: TurnId) -> Result<Option<String>, DbError> {
        self.read(|tx| {
            let current = load_turn(tx, turn)?;
            Ok(tx
                .query_row(
                    "SELECT c.block FROM turn_checkout_threads c JOIN turns t ON t.id = c.turn_id
                     WHERE c.thread_id = ?1 AND t.turn_index < ?2 AND c.block IS NOT NULL
                     ORDER BY t.turn_index DESC LIMIT 1",
                    params![current.thread_id.as_bytes(), current.index],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }
}
