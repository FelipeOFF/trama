//! Counts the thread's working-tree changes against the default branch for the sidebar (#219).

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use trama_core::{CheckoutId, ThreadId};

use crate::thread_diff::checkout::CheckoutGit;
use crate::thread_diff::{DiffError, LineCounts};
use crate::{Runtime, git};

/// What a thread's row says about its branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchStats {
    /// The lines of every checkout with git and a commit; zero when nothing changed.
    Counts(LineCounts),
    /// Why a checkout's diff could not be made.
    Unavailable(DiffError),
}

/// The checkouts still to read and the counts from those already read.
#[derive(Debug)]
pub struct BranchStatsRead {
    pending: VecDeque<(CheckoutId, PathBuf)>,
    total: LineCounts,
}

/// Shares checkout results across the requests in one sidebar refresh.
pub struct BranchStatsPass {
    runtime: Runtime,
    env: Arc<[(OsString, OsString)]>,
    read: HashMap<CheckoutId, Result<LineCounts, DiffError>>,
}

impl std::fmt::Debug for BranchStatsPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BranchStatsPass")
            .field("read", &self.read)
            .finish_non_exhaustive()
    }
}

impl Runtime {
    pub fn branch_stats_pass(&self) -> BranchStatsPass {
        BranchStatsPass {
            runtime: self.clone(),
            env: git::environment(self.inner.home.as_deref()).into(),
            read: HashMap::new(),
        }
    }

    /// The branch stats of each thread, in the order given. Shared checkouts are read once.
    pub async fn branch_stats(&self, threads: Vec<ThreadId>) -> Vec<(ThreadId, BranchStats)> {
        let mut pass = self.branch_stats_pass();
        let mut found = Vec::with_capacity(threads.len());
        for thread in threads {
            let stats = match pass.prepare(thread).await {
                Ok(mut read) => loop {
                    if let Some(stats) = pass.advance(&mut read).await {
                        break stats;
                    }
                },
                Err(stats) => stats,
            };
            found.push((thread, stats));
        }
        found
    }
}

impl BranchStatsPass {
    pub async fn prepare(&self, thread: ThreadId) -> Result<BranchStatsRead, BranchStats> {
        let projects =
            self.runtime.diff_projects(thread).await.map_err(|error| {
                BranchStats::Unavailable(DiffError::Unreadable(error.to_string()))
            })?;
        Ok(BranchStatsRead {
            pending: projects
                .into_iter()
                .map(|(id, _, root)| (id, root))
                .collect(),
            total: LineCounts::default(),
        })
    }

    /// Reads at most one uncached checkout. The caller can change priorities between calls.
    pub async fn advance(&mut self, read: &mut BranchStatsRead) -> Option<BranchStats> {
        let mut read_checkout = false;
        while let Some((checkout, root)) = read.pending.front() {
            let checkout = *checkout;
            let stats = if let Some(stats) = self.read.get(&checkout) {
                stats
            } else {
                if read_checkout {
                    return None;
                }
                let stats = self.checkout_stats(checkout, root.clone()).await;
                read_checkout = true;
                self.read.entry(checkout).or_insert(stats)
            };
            match stats {
                Ok(counts) => read.total += *counts,
                Err(error) => return Some(BranchStats::Unavailable(error.clone())),
            }
            read.pending.pop_front();
        }
        Some(BranchStats::Counts(read.total))
    }

    async fn checkout_stats(
        &self,
        checkout: CheckoutId,
        root: PathBuf,
    ) -> Result<LineCounts, DiffError> {
        let env = Arc::clone(&self.env);
        let guard = Arc::clone(&self.runtime.inner.diff_reads)
            .lock_owned()
            .await;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            match CheckoutGit::new(&env, &root).count(checkout) {
                Err(DiffError::Unavailable) => Ok(LineCounts::default()),
                stats => stats,
            }
        })
        .await
        .unwrap_or_else(|error| Err(DiffError::Unreadable(error.to_string())))
    }
}
