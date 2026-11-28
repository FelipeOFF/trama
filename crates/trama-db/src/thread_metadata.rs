//! O título, o resumo, as keywords e os intents que um pedido em paralelo ao envio gera para a
//! thread (H19).
//!
//! Os pedidos de uma thread podem terminar fora de ordem, inclusive em processos diferentes: cada
//! um recebe um número ao começar, e só grava se nenhum pedido de número maior já gravou.

use rusqlite::{OptionalExtension, params};
use trama_core::{MutationVersion, Thread, ThreadId, ThreadMetadata};

use crate::stored::{non_negative, saturated, unknown};
use crate::threads::{claim_version, clean_title, load_thread};
use crate::{Db, DbError};

impl Db {
    /// Abre um pedido de título da thread e devolve o número dele, maior que o de todos os
    /// pedidos anteriores da thread.
    pub fn request_thread_metadata(&mut self, thread: ThreadId) -> Result<u64, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let requested: i64 = tx.query_row(
                "INSERT INTO thread_metadata (thread_id, requested, updated_at) VALUES (?1, 1, ?2)
                 ON CONFLICT (thread_id) DO UPDATE SET requested = requested + 1, updated_at = ?2
                 RETURNING requested",
                params![thread.as_bytes(), clock.now().as_millis()],
                |row| row.get(0),
            )?;
            non_negative("thread_metadata.requested", requested)
        })
    }

    /// Grava o título e o que o pedido `request` gerou, se nenhum pedido mais novo da thread já
    /// gravou, e devolve a thread com o título novo. Um pedido mais antigo que o último gravado,
    /// invalidado por um título manual, ou um número que nunca foi entregue, não grava nada
    /// e devolve `None`.
    ///
    /// Como em [`Db::rename_thread`], um título vazio tira o título da thread.
    pub fn save_thread_metadata(
        &mut self,
        thread: ThreadId,
        request: u64,
        title: &str,
        metadata: &ThreadMetadata,
        expected: MutationVersion,
    ) -> Result<Option<Thread>, DbError> {
        let title = clean_title(Some(title));
        let keywords = serde_json::json!(metadata.keywords).to_string();
        let intents = serde_json::json!(metadata.intents).to_string();
        self.write(|tx, clock| {
            let now = clock.now();
            let newest = tx.execute(
                "UPDATE thread_metadata SET generated = ?2, summary = ?3, keywords_json = ?4,
                 intents_json = ?5, updated_at = ?6
                 WHERE thread_id = ?1 AND generated < ?2 AND requested >= ?2
                   AND title_invalidated_through < ?2",
                params![
                    thread.as_bytes(),
                    saturated(request),
                    metadata.summary,
                    keywords,
                    intents,
                    now.as_millis()
                ],
            )?;
            if newest == 0 {
                load_thread(tx, thread)?;
                return Ok(None);
            }
            claim_version(tx, thread, expected, now)?;
            tx.execute(
                "UPDATE threads SET title = ?2 WHERE id = ?1",
                params![thread.as_bytes(), title],
            )?;
            load_thread(tx, thread).map(Some)
        })
    }

    /// O resumo, as keywords e os intents que o pedido mais novo gravou na thread; `None` antes
    /// de algum gravar.
    pub fn thread_metadata(&self, thread: ThreadId) -> Result<Option<ThreadMetadata>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let stored: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT summary, keywords_json, intents_json FROM thread_metadata
                     WHERE thread_id = ?1 AND generated > 0",
                    [thread.as_bytes()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            stored
                .map(|(summary, keywords, intents)| {
                    Ok(ThreadMetadata {
                        summary,
                        keywords: list("thread_metadata.keywords_json", &keywords)?,
                        intents: list("thread_metadata.intents_json", &intents)?,
                    })
                })
                .transpose()
        })
    }
}

/// Uma lista de textos gravada em JSON em `column`.
fn list(column: &'static str, json: &str) -> Result<Vec<String>, DbError> {
    serde_json::from_str(json).map_err(|_| unknown(column, json))
}
