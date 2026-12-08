//! Where a file tab reads its file as the thread's last turn left it (#205, L147): the state of
//! the tree that the end of each turn recorded, through the runtime.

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

    /// The file at the absolute path as the thread's last recorded turn left it; none when no
    /// turn recorded its checkout. A failed read says why.
    pub fn read(
        &self,
        path: PathBuf,
    ) -> impl Future<Output = Result<Option<TurnFile>, String>> + use<> {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let task = self
            .host
            .spawn(async move { runtime.turn_file(thread, path).await });
        async move {
            match task.await {
                Ok(read) => read.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            }
        }
    }
}
