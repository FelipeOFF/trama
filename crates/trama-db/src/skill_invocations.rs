//! As skills invocadas em cada thread (I13 do grill do M4b), uma linha por invocação, e quantas
//! vezes cada skill foi invocada em todas as threads, que a listagem das skills usa para cortar
//! primeiro as descrições das menos invocadas (I53).
//!
//! Cada invocação guarda o bloco `hooks` do frontmatter da skill como ele estava, para os hooks
//! valerem até o fim da thread, mesmo em outro processo, e os hooks `once` dele que já rodaram bem
//! e saíram.
//!
//! A invocação exige um turno aberto e avança a `mutation_version` da thread na mesma transação,
//! como as saídas guardadas das tools. Gastar um hook `once` também avança a versão, mas não exige
//! turno aberto: o hook pode rodar antes de o turno existir.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use trama_core::{MutationVersion, ThreadId, Timestamp, TurnId};

use crate::stored::{non_negative, unknown};
use crate::threads::{claim_version, load_thread};
use crate::turns::load_open_turn;
use crate::{Db, DbError};

/// Uma skill invocada num turno da thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInvocation {
    /// O id da invocação, que os hooks `once` gastos citam.
    pub id: i64,
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    /// O nome com que a skill foi invocada.
    pub name: String,
    /// O `SKILL.md` de onde a skill veio.
    pub path: PathBuf,
    /// O bloco `hooks` do frontmatter da skill na invocação, se ela tinha um.
    pub hooks: Option<Value>,
    /// As posições, entre os hooks do bloco, dos hooks `once` que já rodaram bem, em ordem.
    pub spent: Vec<usize>,
    pub invoked_at: Timestamp,
}

impl Db {
    /// Grava que o turno aberto invocou a skill `name`, lida de `path`, com o bloco `hooks` do
    /// frontmatter dela.
    pub fn record_skill_invocation(
        &mut self,
        turn: TurnId,
        name: &str,
        path: &Path,
        hooks: Option<&Value>,
        expected: MutationVersion,
    ) -> Result<SkillInvocation, DbError> {
        self.write(|tx, clock| {
            let thread = load_open_turn(tx, turn)?.thread_id;
            let now = clock.now();
            claim_version(tx, thread, expected, now)?;
            tx.execute(
                "INSERT INTO skill_invocations (thread_id, turn_id, name, path, invoked_at, hooks)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    thread.as_bytes(),
                    turn.as_bytes(),
                    name,
                    path.to_string_lossy(),
                    now.as_millis(),
                    hooks.map(Value::to_string)
                ],
            )?;
            Ok(SkillInvocation {
                id: tx.last_insert_rowid(),
                thread_id: thread,
                turn_id: turn,
                name: name.to_owned(),
                path: path.to_path_buf(),
                hooks: hooks.cloned(),
                spent: Vec::new(),
                invoked_at: now,
            })
        })
    }

    /// Grava que o hook da posição `position` da invocação, um hook `once`, rodou bem e saiu.
    /// Gastar de novo o mesmo hook não muda nada além da versão.
    pub fn spend_skill_hook(
        &mut self,
        invocation: i64,
        position: usize,
        expected: MutationVersion,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let thread: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT thread_id FROM skill_invocations WHERE id = ?1",
                    [invocation],
                    |row| row.get(0),
                )
                .optional()?;
            let thread = thread.ok_or_else(|| DbError::NotFound {
                entity: "skill invocation",
                id: invocation.to_string(),
            })?;
            let now = clock.now();
            claim_version(tx, ThreadId::from_bytes(&thread)?, expected, now)?;
            let position = i64::try_from(position).map_err(|_| unknown("position", position))?;
            tx.execute(
                "INSERT OR IGNORE INTO skill_hooks_spent (invocation_id, position, spent_at)
                 VALUES (?1, ?2, ?3)",
                params![invocation, position, now.as_millis()],
            )?;
            Ok(())
        })
    }

    /// As skills invocadas na thread, na ordem em que foram invocadas.
    pub fn skill_invocations(&self, thread: ThreadId) -> Result<Vec<SkillInvocation>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut spent: HashMap<i64, Vec<usize>> = HashMap::new();
            let mut statement = tx.prepare(
                "SELECT spent.invocation_id, spent.position FROM skill_hooks_spent spent
                 JOIN skill_invocations invocation ON invocation.id = spent.invocation_id
                 WHERE invocation.thread_id = ?1 ORDER BY spent.invocation_id, spent.position",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (invocation, position) = row?;
                let position = usize::try_from(position)
                    .map_err(|_| unknown("skill_hooks_spent.position", position))?;
                spent.entry(invocation).or_default().push(position);
            }
            let mut statement = tx.prepare(
                "SELECT id, turn_id, name, path, hooks, invoked_at FROM skill_invocations
                 WHERE thread_id = ?1 ORDER BY id",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })?;
            rows.map(|row| {
                let (id, turn, name, path, hooks, invoked_at) = row?;
                let hooks = hooks
                    .map(|json| {
                        serde_json::from_str(&json)
                            .map_err(|_| unknown("skill_invocations.hooks", json))
                    })
                    .transpose()?;
                Ok(SkillInvocation {
                    id,
                    thread_id: thread,
                    turn_id: TurnId::from_bytes(&turn)?,
                    name,
                    path: PathBuf::from(path),
                    hooks,
                    spent: spent.remove(&id).unwrap_or_default(),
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
