//! The results of the land threads (#153, L23), on the thread each came from: the turn of a fork
//! of kind `land` that ends with a `<land-result>` block leaves the block there, and the thread's
//! merge indicator (#143) follows the outcome.

use rusqlite::{OptionalExtension as _, params};
use trama_core::{
    LandOutcome, LandReport, LandResult, MergeIndicator, Message, ThreadId, Timestamp, TurnId,
};

use crate::turns::{MESSAGE_COLUMNS, read_message};
use crate::{Db, DbError};

impl Db {
    /// Assistant messages of the completed land turn, in reply order.
    pub fn land_replies(&self, land: ThreadId, turn: TurnId) -> Result<Vec<Message>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE turn_id = ?1 AND thread_id = ?2 AND role = 'assistant'
                   AND EXISTS (SELECT 1 FROM turns WHERE id = ?1 AND state = 'completed')
                   AND EXISTS (SELECT 1 FROM thread_forks WHERE thread_id = ?2 AND kind = 'land')
                 ORDER BY seq"
            ))?;
            statement
                .query_map(params![turn.as_bytes(), land.as_bytes()], read_message)?
                .map(|row| Ok(row?.into_message()?.value))
                .collect()
        })
    }

    /// Keeps the result the turn `turn` of the land thread `land` reported on the thread it came
    /// from, and sets that thread's merge indicator. `None`, with nothing kept, when `land` is not
    /// a land thread, its origin was deleted or the turn already reported.
    pub fn record_land_result(
        &mut self,
        land: ThreadId,
        turn: TurnId,
        report: &LandReport,
    ) -> Result<Option<(ThreadId, LandResult)>, DbError> {
        self.write(|tx, clock| {
            let parent: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT parent_thread_id FROM thread_forks
                     WHERE thread_id = ?1 AND kind = 'land'
                       AND EXISTS (SELECT 1 FROM turns WHERE id = ?2 AND thread_id = ?1
                                   AND state = 'completed')
                       AND parent_thread_id IN (SELECT id FROM threads)",
                    params![land.as_bytes(), turn.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(parent) = parent else {
                return Ok(None);
            };
            let parent = ThreadId::from_bytes(&parent)?;
            let at = clock.now();
            let added = tx.execute(
                "INSERT OR IGNORE INTO thread_land_results
                 (turn_id, thread_id, land_thread_id, outcome, target, commit_sha, ci_status,
                  created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    turn.as_bytes(),
                    parent.as_bytes(),
                    land.as_bytes(),
                    report.outcome.as_str(),
                    report.target,
                    report.commit,
                    report.ci_status,
                    at.as_millis()
                ],
            )?;
            if added == 0 {
                return Ok(None);
            }
            let indicator = match report.outcome {
                LandOutcome::Landed => MergeIndicator::Merged,
                LandOutcome::Failed => MergeIndicator::Failed,
            };
            tx.execute(
                "INSERT INTO thread_marks (thread_id, merge_result) VALUES (?1, ?2)
                 ON CONFLICT (thread_id) DO UPDATE SET merge_result = excluded.merge_result",
                params![parent.as_bytes(), indicator.as_str()],
            )?;
            Ok(Some((
                parent,
                LandResult {
                    land_thread: land,
                    turn,
                    report: report.clone(),
                    at,
                },
            )))
        })
    }

    /// The results of the thread's land threads, the oldest first.
    pub fn land_results(&self, thread: ThreadId) -> Result<Vec<LandResult>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT land_thread_id, turn_id, outcome, target, commit_sha, ci_status, created_at
                 FROM thread_land_results WHERE thread_id = ?1
                 ORDER BY created_at, rowid",
            )?;
            let rows = statement.query_map([thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?;
            let mut results = Vec::new();
            for row in rows {
                let (land, turn, outcome, target, commit, ci_status, at) = row?;
                let outcome = LandOutcome::parse(&outcome).ok_or_else(|| {
                    crate::stored::unknown("thread_land_results.outcome", &outcome)
                })?;
                results.push(LandResult {
                    land_thread: ThreadId::from_bytes(&land)?,
                    turn: TurnId::from_bytes(&turn)?,
                    report: LandReport {
                        outcome,
                        target,
                        commit,
                        ci_status,
                    },
                    at: Timestamp::from_millis(at),
                });
            }
            Ok(results)
        })
    }
}
