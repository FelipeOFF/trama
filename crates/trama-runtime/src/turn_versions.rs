//! The tree's state at the end of each turn (#205, L147): the end of a provider turn syncs the
//! thread's checkout, as the end of an ACP agent's turn already did, and both record the state of
//! the tree for the turn, so the file pane can show a file as the thread's last turn left it.

use tokio::sync::mpsc::UnboundedSender;
use trama_core::Turn;
use trama_db::SyncWarning;

use crate::runtime::Inner;
use crate::{RuntimeError, TurnEvent};

/// Takes the same edit reservation as the editor and tools before recording the disk state.
pub async fn sync_provider_turn(inner: &Inner, turn: &Turn, events: &UnboundedSender<TurnEvent>) {
    match snapshot(inner, turn).await {
        Ok(warnings) if !warnings.is_empty() => {
            let _ = events.send(TurnEvent::Synced { warnings });
        }
        Ok(_) => {}
        Err(error) => {
            let message = inner.redactions().text(&error).into_owned();
            tracing::warn!(%message, "the thread's checkout did not sync at the end of the turn");
            let _ = events.send(TurnEvent::SyncFailed { message });
        }
    }
}

async fn snapshot(inner: &Inner, turn: &Turn) -> Result<Vec<SyncWarning>, String> {
    let (thread, id) = (turn.thread_id, turn.id);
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
    let _reservation = tokio::task::spawn_blocking(move || {
        trama_tools::reserve(
            workspace.as_deref().unwrap_or(&root),
            &root,
            &trama_tools::CancellationToken::new(),
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    inner
        .db
        .run(move |db| {
            let Some(isolation) = db.working_isolation(thread)? else {
                let checkout = db.thread(thread)?.checkout_id;
                return Ok(db.sync_turn(id, checkout)?.warnings);
            };
            let mut warnings = Vec::new();
            // The pieces have their own checkouts. The directory grouping them has no tree.
            for checkout in isolation.pieces.iter().filter_map(|piece| piece.checkout) {
                match db.sync_turn_only(id, checkout) {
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
    /// The file at the absolute `path` as the thread's last turn that recorded the tree left it;
    /// none when no turn of the thread recorded a checkout that holds the path.
    pub async fn turn_file(
        &self,
        thread: trama_core::ThreadId,
        path: std::path::PathBuf,
    ) -> Result<Option<trama_db::TurnFile>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.turn_file(thread, &path))
            .await
    }
}
