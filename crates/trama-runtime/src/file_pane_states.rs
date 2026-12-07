//! What each thread's file pane shows (#201), kept so it comes back when the thread opens again,
//! also after a restart.

use std::path::PathBuf;

use trama_core::{CheckoutId, ThreadId};

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// The state the thread's file pane kept, as the app's JSON; none when it kept none.
    pub async fn file_pane_state(&self, thread: ThreadId) -> Result<Option<String>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.file_pane_state(thread))
            .await
    }

    /// Queues the state of the thread's file pane in call order; none drops it.
    pub fn set_file_pane_state(
        &self,
        thread: ThreadId,
        state: Option<String>,
    ) -> impl Future<Output = Result<(), RuntimeError>> + use<> {
        let answer = self
            .inner
            .db
            .enqueue(move |db| db.set_file_pane_state(thread, state.as_deref()));
        async move { Ok(answer?.await.map_err(|_| RuntimeError::Stopped)??) }
    }

    /// Queues a rewrite after earlier pane writes and before subsequent pane reads.
    pub fn rewrite_file_pane_states<F>(
        &self,
        root: PathBuf,
        rewrite: F,
    ) -> impl Future<Output = Result<(), RuntimeError>> + use<F>
    where
        F: FnMut(&str, &[CheckoutId]) -> Option<String> + Send + 'static,
    {
        let answer = self
            .inner
            .db
            .enqueue(move |db| db.rewrite_file_pane_states(&root, rewrite));
        async move { Ok(answer?.await.map_err(|_| RuntimeError::Stopped)??) }
    }
}
