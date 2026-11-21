//! As skills invocadas em cada thread (I13 do grill do M4b), uma linha por invocação, e quantas
//! vezes cada skill foi invocada em todas as threads, que a listagem das skills usa para cortar
//! primeiro as descrições das menos invocadas (I53).
//!
//! A invocação exige um turno aberto e avança a `mutation_version` da thread na mesma transação,
//! como as saídas guardadas das tools.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::params;
use trama_core::{MutationVersion, ThreadId, Timestamp, TurnId};

use crate::stored::non_negative;
use crate::threads::{claim_version, load_thread};
use crate::turns::load_open_turn;
use crate::{Db, DbError};

/// Uma skill invocada num turno da thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInvocation {
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    /// O nome com que a skill foi invocada.
    pub name: String,
    /// O `SKILL.md` de onde a skill veio.
    pub path: PathBuf,
    pub invoked_at: Timestamp,
}

impl Db {
    /// Grava que o turno aberto invocou a skill `name`, lida de `path`.
    pub fn record_skill_invocation(
        &mut self,
        turn: TurnId,
        name: &str,
        path: &Path,
        expected: MutationVersion,
    ) -> Result<SkillInvocation, DbError> {
        self.write(|tx, clock| {
            let thread = load_open_turn(tx, turn)?.thread_id;
            let now = clock.now();
            claim_version(tx, thread, expected, now)?;
            tx.execute(
                "INSERT INTO skill_invocations (thread_id, turn_id, name, path, invoked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    thread.as_bytes(),
                    turn.as_bytes(),
                    name,
                    path.to_string_lossy(),
                    now.as_millis()
                ],
            )?;
            Ok(SkillInvocation {
                thread_id: thread,
                turn_id: turn,
                name: name.to_owned(),
                path: path.to_path_buf(),
                invoked_at: now,
            })
        })
    }

    /// As skills invocadas na thread, na ordem em que foram invocadas.
    pub fn skill_invocations(&self, thread: ThreadId) -> Result<Vec<SkillInvocation>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT turn_id, name, path, invoked_at FROM skill_invocations
                 WHERE thread_id = ?1 ORDER BY id",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            rows.map(|row| {
                let (turn, name, path, invoked_at) = row?;
                Ok(SkillInvocation {
                    thread_id: thread,
                    turn_id: TurnId::from_bytes(&turn)?,
                    name,
                    path: PathBuf::from(path),
                    invoked_at: Timestamp::from_millis(invoked_at),
                })
            })
            .collect()
        })
    }

    /// Quantas vezes cada skill foi invocada, pelo nome, somando todas as threads da instância.
    pub fn skill_invocation_counts(&self) -> Result<HashMap<String, u64>, DbError> {
        self.read(|tx| {
            let mut statement =
                tx.prepare("SELECT name, count(*) FROM skill_invocations GROUP BY name")?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            rows.map(|row| {
                let (name, count) = row?;
                Ok((name, non_negative("skill_invocations.count", count)?))
            })
            .collect()
        })
    }
}
