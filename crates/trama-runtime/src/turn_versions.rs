//! The tree's state at the end of each turn (#205, L147): the end of a provider turn syncs the
//! thread's checkout, as the end of an ACP agent's turn already did, and both record the state of
//! the tree for the turn, so the file pane can show a file as the thread's last turn left it.

use trama_core::{CheckoutId, Turn};
use trama_db::{IsolationKind, SyncWarning};

use crate::RuntimeError;
use crate::runtime::Inner;

/// Brings what the turn wrote in the thread's checkout to its timeline and records for the turn
/// the state of its tree. A thread working in an isolated copy records instead the state of each
/// piece of the copy without git, which [`crate::isolation::sync_copies`] synced; the pieces with
/// git keep the work in their branch, and the copy gets no tree of its own.
pub async fn sync_provider_turn(
    inner: &Inner,
    turn: &Turn,
) -> Result<Vec<SyncWarning>, RuntimeError> {
    let (thread, id) = (turn.thread_id, turn.id);
    inner
        .db
        .run(move |db| {
            if let Some(isolation) = db.working_isolation(thread)? {
                let copies: Vec<CheckoutId> = isolation
                    .pieces
                    .iter()
                    .filter(|piece| piece.kind == IsolationKind::Timeline)
                    .filter_map(|piece| piece.checkout)
                    .collect();
                db.record_turn_versions(id, &copies)?;
                return Ok(Vec::new());
            }
            let checkout = db.thread(thread)?.checkout_id;
            Ok(db.sync_turn(id, checkout)?.warnings)
        })
        .await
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
