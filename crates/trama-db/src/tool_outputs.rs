//! As saídas longas de tool, guardadas com a thread em páginas (H12).
//!
//! O runtime decide o tamanho da página e corta a saída; o banco guarda as páginas de uma tool
//! call do turno sob um handle `out_…` sorteado e devolve cada página só para a thread do turno.
//! A retenção exige um turno aberto e avança a `mutation_version` da thread na mesma transação.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{MutationVersion, ThreadId, Timestamp, TurnId};

use crate::threads::claim_version;
use crate::turns::load_open_turn;
use crate::{Db, DbError};

/// Uma saída de tool guardada em páginas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedOutput {
    /// O handle com que o modelo lê as páginas: `out_` e 12 dígitos hexadecimais.
    pub handle: String,
    /// Quantas páginas a saída tem, contadas de 1.
    pub pages: u32,
}

impl Db {
    /// Guarda as páginas da saída da tool call `tool_use_id` do turno, na ordem, e devolve o
    /// handle sorteado para ela.
    pub fn retain_tool_output(
        &mut self,
        turn: TurnId,
        tool_use_id: &str,
        pages: &[String],
        expected: MutationVersion,
    ) -> Result<RetainedOutput, DbError> {
        if pages.is_empty() {
            return Err(DbError::EmptyToolOutput);
        }
        let pages: Vec<String> = pages.iter().map(|page| self.redacted_text(page)).collect();
        let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
        self.write(|tx, clock| {
            let thread = load_open_turn(tx, turn)?.thread_id;
            let now = clock.now();
            claim_version(tx, thread, expected, now)?;
            let handle = insert_output(tx, thread, turn, tool_use_id, count, now)?;
            let mut insert = tx.prepare(
                "INSERT INTO tool_output_pages (handle, page, content) VALUES (?1, ?2, ?3)",
            )?;
            for (page, content) in (1..).zip(&pages) {
                insert.execute(params![handle, page, content])?;
            }
            Ok(RetainedOutput {
                handle,
                pages: count,
            })
        })
    }

    /// A saída guardada com este handle na thread, se existe.
    pub fn tool_output(
        &self,
        thread: ThreadId,
        handle: &str,
    ) -> Result<Option<RetainedOutput>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT handle, pages FROM tool_outputs WHERE handle = ?1 AND thread_id = ?2",
                params![handle, thread.as_bytes()],
                |row| {
                    Ok(RetainedOutput {
                        handle: row.get(0)?,
                        pages: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// A página `page`, contada de 1, da saída guardada com este handle na thread, se existe.
    pub fn tool_output_page(
        &self,
        thread: ThreadId,
        handle: &str,
        page: u32,
    ) -> Result<Option<String>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT content FROM tool_output_pages
                 JOIN tool_outputs USING (handle)
                 WHERE handle = ?1 AND thread_id = ?2 AND page = ?3",
                params![handle, thread.as_bytes(), page],
                |row| row.get(0),
            )
            .optional()?)
    }
}

/// Grava a saída com um handle sorteado e devolve o handle. Um sorteio que repete um handle
/// existente não grava nada e sorteia de novo.
fn insert_output(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: TurnId,
    tool_use_id: &str,
    pages: u32,
    now: Timestamp,
) -> Result<String, DbError> {
    loop {
        let handle: Option<String> = tx
            .query_row(
                "INSERT INTO tool_outputs (handle, thread_id, turn_id, tool_use_id, pages,
                 created_at)
                 VALUES ('out_' || lower(hex(randomblob(6))), ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (handle) DO NOTHING
                 RETURNING handle",
                params![
                    thread.as_bytes(),
                    turn.as_bytes(),
                    tool_use_id,
                    pages,
                    now.as_millis()
                ],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(handle) = handle {
            return Ok(handle);
        }
    }
}
