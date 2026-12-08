//! Where a file tab reads its file as it was before the thread's last turn (#205, L147, L172):
//! the state of the tree that the start of each turn recorded, through the runtime.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use trama_core::ThreadId;
use trama_runtime::TurnFile;

use crate::host::Host;

/// The thread's recorded turns, for the tabs of its file pane.
#[derive(Clone)]
pub struct TurnFiles {
    thread: ThreadId,
    host: Arc<Host>,
}

impl std::fmt::Debug for TurnFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnFiles")
            .field("thread", &self.thread)
            .finish_non_exhaustive()
    }
}

impl TurnFiles {
    pub const fn new(thread: ThreadId, host: Arc<Host>) -> Self {
        Self { thread, host }
    }

    /// The file at the absolute path as it was before the thread's last turn; none when the last
    /// turn did not record its checkout at its start. A failed read says why.
    pub fn read(
        &self,
        path: PathBuf,
    ) -> impl Future<Output = Result<Option<TurnFile>, String>> + use<> {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let task = self
            .host
            .spawn(async move { runtime.file_before_last_turn(thread, path).await });
        async move {
            match task.await {
                Ok(read) => read.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            }
        }
    }
}
