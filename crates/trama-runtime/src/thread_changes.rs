//! Whether a thread has changes, for the right-side drawer (L152): "Toggle Right Sidebar", with no
//! panel chosen, opens the Changes panel when the thread has changes and the Project panel when it
//! has none, as the reference's `ThreadDiff::selected_live_set_has_changes`.
//!
//! Until the Changes panel brings the diff of the thread (#206), a thread has changes when its
//! checkout has uncommitted changes, new files included, or differs from the default branch
//! recorded for `origin`.

use trama_core::ThreadId;

use crate::git;
use crate::{Runtime, RuntimeError};

/// The `.gitignore` the checkout's marker makes in `.trama/`, which is not the thread's change.
const MARKER_IGNORE: &str = ":(exclude).trama/.gitignore";

impl Runtime {
    /// Whether the thread's checkout has changes: uncommitted ones, or a difference from the
    /// default branch. A checkout outside git has none.
    pub async fn thread_has_changes(&self, thread: ThreadId) -> Result<bool, RuntimeError> {
        let root = self.thread_checkout(thread).await?.root;
        let env = git::environment(self.inner.home.as_deref());
        let changed = tokio::task::spawn_blocking(move || {
            let status = git::run(
                &env,
                &root,
                &[
                    "status",
                    "--porcelain",
                    "--untracked-files=all",
                    "--",
                    ".",
                    MARKER_IGNORE,
                ],
            );
            if !status.success {
                return false;
            }
            if !status.stdout.trim().is_empty() {
                return true;
            }
            let Some(head) = git::run(
                &env,
                &root,
                &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
            )
            .text() else {
                return false;
            };
            let range = format!("{head}...HEAD");
            let diff = git::run(
                &env,
                &root,
                &["diff", "--name-only", "--no-ext-diff", &range],
            );
            diff.success && !diff.stdout.trim().is_empty()
        })
        .await;
        Ok(changed.unwrap_or(false))
    }
}
