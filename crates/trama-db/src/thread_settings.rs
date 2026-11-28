//! A última versão aceita de cada arquivo de settings que a thread lê (I69 do grill do M4b), com a
//! fonte do arquivo, as settings dele em JSON e a versão que um hook `ConfigChange` barrou, se há
//! uma. Gravar avança a `mutation_version` da thread, como as outras gravações nela.

use std::path::PathBuf;

use rusqlite::params;
use serde_json::{Map, Value};
use trama_core::{MutationVersion, ThreadId};

use crate::stored::unknown;
use crate::threads::{claim_version, load_thread};
use crate::workspaces::path_text;
use crate::{Db, DbError};

/// A versão de um arquivo de settings que a thread aceitou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedSettings {
    /// A fonte do arquivo, como `workspace` ou `claude_local`.
    pub source: String,
    pub file: PathBuf,
    /// As settings da versão aceita.
    pub settings: Map<String, Value>,
    /// As settings da versão que um hook barrou depois, que a thread não usa.
    pub barred: Option<Map<String, Value>>,
}

impl Db {
    /// As versões que a thread aceitou, uma por arquivo, em ordem de fonte e de arquivo.
    pub fn accepted_settings(&self, thread: ThreadId) -> Result<Vec<AcceptedSettings>, DbError> {
        self.read(|tx| {
            if load_thread(tx, thread)?.archived {
                crate::fork::check_published(tx, thread)?;
            }
            let mut statement = tx.prepare(
                "SELECT source, file, settings, barred FROM thread_settings WHERE thread_id = ?1
                 ORDER BY source, file",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?;
            rows.map(|row| {
                let (source, file, settings, barred) = row?;
                Ok(AcceptedSettings {
                    source,
                    file: PathBuf::from(file),
                    settings: object(settings)?,
                    barred: barred.map(object).transpose()?,
                })
            })
            .collect()
        })
    }

    /// Grava que a thread aceitou estas versões, no lugar das que ela tinha dos mesmos arquivos,
    /// sem versão barrada.
    pub fn accept_settings(
        &mut self,
        thread: ThreadId,
        accepted: &[AcceptedSettings],
        expected: MutationVersion,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            claim_version(tx, thread, expected, now)?;
            for version in accepted {
                tx.execute(
                    "INSERT INTO thread_settings
                         (thread_id, source, file, settings, barred, accepted_at)
                     VALUES (?1, ?2, ?3, ?4, NULL, ?5)
                     ON CONFLICT (thread_id, source, file) DO UPDATE SET
                         settings = excluded.settings, barred = NULL,
                         accepted_at = excluded.accepted_at",
                    params![
                        thread.as_bytes(),
                        version.source,
                        path_text(&version.file)?,
                        Value::Object(version.settings.clone()).to_string(),
                        now.as_millis()
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Grava a versão do arquivo que um hook barrou na thread, que segue com a aceita. Um arquivo
    /// que a thread não aceitou não muda nada além da versão.
    pub fn bar_settings(
        &mut self,
        thread: ThreadId,
        source: &str,
        file: &std::path::Path,
        barred: &Map<String, Value>,
        expected: MutationVersion,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            claim_version(tx, thread, expected, clock.now())?;
            tx.execute(
                "UPDATE thread_settings SET barred = ?4
                 WHERE thread_id = ?1 AND source = ?2 AND file = ?3",
                params![
                    thread.as_bytes(),
                    source,
                    path_text(file)?,
                    Value::Object(barred.clone()).to_string()
                ],
            )?;
            Ok(())
        })
    }
}

/// O objeto JSON gravado numa coluna de settings.
fn object(json: String) -> Result<Map<String, Value>, DbError> {
    match serde_json::from_str(&json) {
        Ok(Value::Object(settings)) => Ok(settings),
        _ => Err(unknown("thread_settings.settings", json)),
    }
}
