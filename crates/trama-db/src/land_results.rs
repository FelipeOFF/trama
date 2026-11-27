//! The results of the land threads (#153, L23), on the thread each came from: the turn of a fork
//! of kind `land` that ends with a `<land-result>` block leaves the block there, and the thread's
//! merge indicator (#143) follows the outcome.

use std::fmt::Write as _;

use rusqlite::{OptionalExtension as _, Transaction, params};
use trama_core::external::{ExternalBlock, ExternalContent, MessageKind};
use trama_core::{
    ContentBlock, LandOutcome, LandReport, LandResult, MergeIndicator, ThreadId, Timestamp, Turn,
    TurnId,
};

use crate::turns::{MESSAGE_COLUMNS, read_message};
use crate::{Db, DbError, IsolationKind};

/// Records the result and indicator in the same transaction as the completed turn.
pub fn record(tx: &Transaction<'_>, turn: &Turn, at: Timestamp) -> Result<(), DbError> {
    let parent: Option<Vec<u8>> = tx
        .query_row(
            "SELECT parent_thread_id FROM thread_forks
             WHERE thread_id = ?1 AND kind = 'land'",
            [turn.thread_id.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(parent) = parent else {
        return Ok(());
    };
    let Some(report) = read_report(tx, turn.id)? else {
        return Ok(());
    };
    if report.outcome == LandOutcome::Landed
        && report.commit.is_none()
        && !merged_timeline(tx, turn.thread_id)?
    {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO thread_land_results
         (turn_id, thread_id, land_thread_id, outcome, target, commit_sha, ci_status,
          created_at, reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            turn.id.as_bytes(),
            parent,
            turn.thread_id.as_bytes(),
            report.outcome.as_str(),
            report.target,
            report.commit,
            report.ci_status,
            at.as_millis(),
            report.reason,
        ],
    )?;
    let indicator = match report.outcome {
        LandOutcome::Landed => MergeIndicator::Merged,
        LandOutcome::Failed => MergeIndicator::Failed,
    };
    tx.execute(
        "INSERT INTO thread_marks (thread_id, merge_result) VALUES (?1, ?2)
         ON CONFLICT (thread_id) DO UPDATE SET merge_result = excluded.merge_result",
        params![parent, indicator.as_str()],
    )?;
    Ok(())
}

/// A checkout merged by timeline can report success without a git commit.
fn merged_timeline(tx: &Transaction<'_>, thread: ThreadId) -> Result<bool, DbError> {
    let merged = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM thread_marks WHERE thread_id = ?1 AND merge_result = 'merged')",
        [thread.as_bytes()],
        |row| row.get(0),
    )?;
    Ok(merged
        && crate::isolation::isolation_of(tx, thread)?.is_some_and(|isolation| {
            !isolation.pieces.is_empty()
                && isolation
                    .pieces
                    .iter()
                    .all(|piece| piece.kind == IsolationKind::Timeline)
        }))
}

fn read_report(tx: &Transaction<'_>, turn: TurnId) -> Result<Option<LandReport>, DbError> {
    let message = tx
        .query_row(
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE turn_id = ?1 AND role = 'assistant'
                 ORDER BY seq DESC LIMIT 1"
            ),
            [turn.as_bytes()],
            read_message,
        )
        .optional()?;
    let Some(message) = message else {
        return Ok(None);
    };
    let mut reply = String::new();
    for block in message.into_message()?.value.content {
        append_reply(&mut reply, &block);
    }
    Ok(LandReport::find(&reply))
}

fn append_reply(reply: &mut String, block: &ContentBlock) {
    match block {
        ContentBlock::Text { text } => {
            let _ = writeln!(reply, "{text}");
        }
        ContentBlock::External(ExternalBlock::Message(message))
            if message.kind == MessageKind::Agent =>
        {
            for content in &message.content {
                if let ExternalContent::Text { text } = content {
                    let _ = writeln!(reply, "{text}");
                }
            }
        }
        _ => {}
    }
}

impl Db {
    /// The parent to notify after a land turn has recorded a result.
    pub fn land_result_parent(&self, turn: TurnId) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| {
            let parent: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT thread_id FROM thread_land_results WHERE turn_id = ?1",
                    [turn.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(parent.as_deref().map(ThreadId::from_bytes).transpose()?)
        })
    }

    /// The results of the thread's land threads, the oldest first.
    pub fn land_results(&self, thread: ThreadId) -> Result<Vec<LandResult>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT land_thread_id, turn_id, outcome, target, commit_sha, ci_status, created_at, reason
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
                    row.get::<_, Option<String>>(7)?,
                ))
            })?;
            let mut results = Vec::new();
            for row in rows {
                let (land, turn, outcome, target, commit, ci_status, at, reason) = row?;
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
                        reason,
                    },
                    at: Timestamp::from_millis(at),
                });
            }
            Ok(results)
        })
    }
}
