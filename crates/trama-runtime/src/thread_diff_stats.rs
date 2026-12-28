//! The diff of the branch a thread's sidebar row shows (#219, B9 of #164), as the reference's
//! `BranchDiffStats`: the lines added and deleted in the thread's checkouts against the default
//! branch, whatever base the thread's diff compares with. It is the diff of [`crate::ThreadDiff`]
//! with the Branch base, only counted.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use trama_core::{CheckoutId, DiffBase, ThreadId};

use crate::thread_diff::{DiffError, LineCounts, checkout_diff};
use crate::{Runtime, git};

/// What a thread's row says about its branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchStats {
    /// The lines of every checkout with git and a commit; zero when nothing changed.
    Counts(LineCounts),
    /// Why a checkout's diff could not be made.
    Unavailable(DiffError),
}

/// The lines of a checkout; `None` for one without git or without a commit, which has no branch
/// to compare.
type CheckoutStats = Result<Option<LineCounts>, DiffError>;

impl Runtime {
    /// The branch stats of each thread, in the order given. A checkout the threads share is read
    /// once. A thread that cannot be read says why in its own stats.
    pub async fn branch_stats(&self, threads: Vec<ThreadId>) -> Vec<(ThreadId, BranchStats)> {
        let env: Arc<[(OsString, OsString)]> = git::environment(self.inner.home.as_deref()).into();
        let mut read: HashMap<CheckoutId, CheckoutStats> = HashMap::new();
        let mut found = Vec::with_capacity(threads.len());
        for thread in threads {
            let projects = match self.diff_projects(thread).await {
                Ok(projects) => projects,
                Err(error) => {
                    let error = DiffError::Unreadable(error.to_string());
                    found.push((thread, BranchStats::Unavailable(error)));
                    continue;
                }
            };
            for (checkout, _, root) in &projects {
                if !read.contains_key(checkout) {
                    let stats = self.checkout_stats(Arc::clone(&env), root.clone(), *checkout);
                    read.insert(*checkout, stats.await);
                }
            }
            let total = sum(projects.iter().map(|(checkout, ..)| &read[checkout]));
            found.push((thread, total));
        }
        found
    }

    /// Reads one checkout, taking its turn among the diff reads, so the Changes panel does not
    /// wait for all of them.
    async fn checkout_stats(
        &self,
        env: Arc<[(OsString, OsString)]>,
        root: PathBuf,
        checkout: CheckoutId,
    ) -> CheckoutStats {
        let guard = Arc::clone(&self.inner.diff_reads).lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            count(&env, &root, checkout)
        })
        .await
        .unwrap_or_else(|error| Err(DiffError::Unreadable(error.to_string())))
    }
}

fn count(env: &[(OsString, OsString)], root: &Path, checkout: CheckoutId) -> CheckoutStats {
    let has_commit = root.is_dir()
        && git::run(
            env,
            root,
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        )
        .success;
    if !has_commit {
        return Ok(None);
    }
    let (_, changes) = checkout_diff(env, root, &DiffBase::default_branch(), checkout);
    match changes {
        Ok(files) => {
            let mut total = LineCounts::default();
            for file in files {
                total += file.counts;
            }
            Ok(Some(total))
        }
        Err(DiffError::Unavailable) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The lines of the thread's checkouts, or the first reason one could not be read.
fn sum<'a>(checkouts: impl Iterator<Item = &'a CheckoutStats>) -> BranchStats {
    let mut total = LineCounts::default();
    for stats in checkouts {
        match stats {
            Ok(counts) => total += counts.unwrap_or_default(),
            Err(error) => return BranchStats::Unavailable(error.clone()),
        }
    }
    BranchStats::Counts(total)
}
