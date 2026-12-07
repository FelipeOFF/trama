//! The setting `git.ignore_trama_dir` (L154): the Trama keeps `/.trama/` in the
//! `.git/info/exclude` of a thread's checkout, which is local and never enters the repository, and
//! takes its own line out when the setting goes back to `false`. A line the person wrote stays.

use std::io;
use std::path::{Path, PathBuf};

use trama_core::ThreadId;

use crate::git;
use crate::{Runtime, RuntimeError};

/// The setting.
pub const IGNORE_TRAMA_DIR_SETTING: &str = "git.ignore_trama_dir";
/// The comment that marks the line as the Trama's, so it is the only one taken out.
const MARK: &str = "# Added by Trama (git.ignore_trama_dir)";
const LINE: &str = "/.trama/";

impl Runtime {
    /// Puts `/.trama/` in the exclude file of the thread's checkout, or takes the Trama's line
    /// out, as `git.ignore_trama_dir` says. A checkout outside git is left alone.
    pub async fn exclude_trama_dir(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        let workspace = self.thread_workspace_root(thread).await?;
        let enabled = self
            .inner
            .settings(workspace.as_deref())?
            .get::<bool>(IGNORE_TRAMA_DIR_SETTING)?
            .unwrap_or(false);
        let root = self.thread_checkout(thread).await?.root;
        let env = git::environment(self.inner.home.as_deref());
        let applied = tokio::task::spawn_blocking(move || {
            let Some(exclude) = exclude_file(&env, &root) else {
                return Ok(());
            };
            apply(&exclude, enabled)
        })
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)));
        if let Err(error) = applied {
            tracing::warn!(%error, "the exclude file of the checkout was not updated");
        }
        Ok(())
    }
}

/// The checkout's exclude file, as git finds it, also in a linked worktree.
fn exclude_file(env: &[(std::ffi::OsString, std::ffi::OsString)], root: &Path) -> Option<PathBuf> {
    let found = git::run(env, root, &["rev-parse", "--git-path", "info/exclude"]).text()?;
    Some(root.join(found))
}

/// Writes the exclude file with or without the Trama's line.
fn apply(exclude: &Path, enabled: bool) -> io::Result<()> {
    let current = match std::fs::read_to_string(exclude) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !enabled => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let without = without_mark(&current);
    let wanted = if enabled {
        let separator = if without.is_empty() || without.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{without}{separator}{MARK}\n{LINE}\n")
    } else {
        without
    };
    if wanted == current {
        return Ok(());
    }
    if let Some(folder) = exclude.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(exclude, wanted)
}

/// Removes only the intact pair written by Trama.
fn without_mark(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        if line.trim_end_matches(['\r', '\n']) == MARK
            && lines
                .peek()
                .is_some_and(|next| next.trim_end_matches(['\r', '\n']) == LINE)
        {
            lines.next();
        } else {
            kept.push_str(line);
        }
    }
    kept
}
