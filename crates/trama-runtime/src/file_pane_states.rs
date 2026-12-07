//! What each thread's file pane shows (#201), kept so it comes back when the thread opens again,
//! also after a restart.

use trama_core::ThreadId;

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// The state the thread's file pane kept, as the app's JSON; none when it kept none.
    pub async fn file_pane_state(&self, thread: ThreadId) -> Result<Option<String>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.file_pane_state(thread))
            .await
    }

    /// Keeps the state of the thread's file pane; none drops it.
    pub async fn set_file_pane_state(
        &self,
        thread: ThreadId,
        state: Option<String>,
    ) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.set_file_pane_state(thread, state.as_deref()))
            .await
    }
}
