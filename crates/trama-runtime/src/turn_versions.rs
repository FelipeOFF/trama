//! The tree's state at the start and at the end of each turn (#205, L147, L172): a provider turn
//! and an ACP agent's turn sync the thread's checkout before the turn's tools and at its end, and
//! record the state of the tree for the turn, so the file pane can show a file as it was before the
//! thread's last turn.

use tokio::sync::mpsc::UnboundedSender;
use trama_core::Turn;
use trama_db::{SyncWarning, TurnMoment};

use crate::runtime::Inner;
use crate::{RuntimeError, TurnEvent};

/// Syncs the thread's checkout and records its state for the turn at the moment, under the same
/// edit reservation as the editor and the tools. A failure is told in the turn's events and the
/// turn goes on.
pub async fn sync_turn(
    inner: &Inner,
    turn: &Turn,
    moment: TurnMoment,
    events: &UnboundedSender<TurnEvent>,
) {
    match snapshot(inner, turn, moment).await {
        Ok(warnings) if !warnings.is_empty() => {
            let _ = events.send(TurnEvent::Synced { warnings });
        }
        Ok(_) => {}
        Err(error) => {
            let message = inner.redactions().text(&error).into_owned();
            tracing::warn!(%message, ?moment, "the thread's checkout did not sync for the turn");
            let _ = events.send(TurnEvent::SyncFailed { message });
        }
    }
    if moment == TurnMoment::Start {
        inner.events.send(crate::InstanceEvent::TurnBaseChanged {
            thread: turn.thread_id,
        });
    }
}

pub async fn snapshot(
    inner: &Inner,
    turn: &Turn,
    moment: TurnMoment,
) -> Result<Vec<SyncWarning>, String> {
    let reservation = reserve(inner, turn).await?;
    snapshot_reserved(inner, turn, moment, &reservation).await
}

pub async fn reserve(inner: &Inner, turn: &Turn) -> Result<trama_tools::Reservation, String> {
    let thread = turn.thread_id;
    let (workspace, root) = inner
        .db
        .run(move |db| {
            let record = db.thread(thread)?;
            let root = crate::virtual_workspace::thread_scope(db, thread)?.root;
            let workspace = db.workspace_root(record.workspace_id)?;
            Ok((workspace, root))
        })
        .await
        .map_err(|error| error.to_string())?;
    // Wait outside the database worker. A cancelled turn can still have finished disk edits.
    tokio::task::spawn_blocking(move || {
        trama_tools::reserve(
            workspace.as_deref().unwrap_or(&root),
            &root,
            &trama_tools::CancellationToken::new(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn snapshot_reserved(
    inner: &Inner,
    turn: &Turn,
    moment: TurnMoment,
    _reservation: &trama_tools::Reservation,
) -> Result<Vec<SyncWarning>, String> {
    let (thread, id) = (turn.thread_id, turn.id);
    inner
        .db
        .run(move |db| {
            let Some(isolation) = db.working_isolation(thread)? else {
                let checkout = db.thread(thread)?.checkout_id;
                return Ok(db.sync_turn(id, moment, checkout)?.warnings);
            };
            let mut warnings = Vec::new();
            // The pieces have their own checkouts. The directory grouping them has no tree.
            for checkout in isolation.pieces.iter().filter_map(|piece| piece.checkout) {
                match db.sync_turn_only(id, moment, checkout) {
                    Ok(synced) => warnings.extend(synced.warnings),
                    Err(error) => warnings.push(SyncWarning::RepositorySkipped {
                        checkout,
                        reason: error.to_string(),
                    }),
                }
            }
            Ok(warnings)
        })
        .await
        .map_err(|error| error.to_string())
}

impl crate::Runtime {
    /// The file at the absolute `path` as it was before the thread's last turn, as the reference's
    /// "Before Last Turn"; none when the last turn did not record the checkout at its start.
    pub async fn file_before_last_turn(
        &self,
        thread: trama_core::ThreadId,
        path: std::path::PathBuf,
    ) -> Result<Option<trama_db::TurnFile>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.file_before_last_turn(thread, &path))
            .await
    }

    /// The state of the checkout before the thread's last turn, the base of the diff of the last
    /// turn (#206); none when the last turn did not record its start.
    pub async fn before_last_turn(
        &self,
        thread: trama_core::ThreadId,
        checkout: trama_core::CheckoutId,
    ) -> Result<Option<trama_db::TurnVersion>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.before_last_turn(thread, checkout))
            .await
    }
}
