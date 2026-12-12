//! The comparison base of a thread's diff (#206, #207, L149).
//!
//! It is the default branch or the one the person picked ("Branch"), the last commit ("Last
//! Commit") or the tree before the thread's last turn ("Last Turn").
//!
//! The base the person chose stays with the thread (L199), and a "seen" mark holds for the base it
//! was made in (L200), so the base has a stored form: its kind, the branch picked in each checkout,
//! and the key of the marks.

use std::collections::BTreeMap;

use crate::CheckoutId;
use crate::names::UnknownName;

/// The comparison base of the diff.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffBase {
    /// The merge base of `HEAD` and a branch: the one picked, or the default one.
    Branch {
        branches: BTreeMap<CheckoutId, String>,
    },
    /// `HEAD`: every change not yet committed.
    LastCommit,
    /// The tree before the thread's last turn (#207): what that turn changed, and what changed
    /// on disk since.
    LastTurn,
}

const BRANCH: &str = "branch";
const LAST_COMMIT: &str = "last_commit";
const LAST_TURN: &str = "last_turn";

impl DiffBase {
    /// The default branch.
    pub const fn default_branch() -> Self {
        Self::Branch {
            branches: BTreeMap::new(),
        }
    }

    pub fn branch_for(&self, checkout: CheckoutId) -> Option<&str> {
        match self {
            Self::Branch { branches } => branches.get(&checkout).map(String::as_str),
            Self::LastCommit | Self::LastTurn => None,
        }
    }

    #[must_use]
    pub fn with_branch(&self, checkout: CheckoutId, branch: String) -> Self {
        let mut branches = match self {
            Self::Branch { branches } => branches.clone(),
            Self::LastCommit | Self::LastTurn => BTreeMap::new(),
        };
        branches.insert(checkout, branch);
        Self::Branch { branches }
    }

    /// The stored name of the kind of base.
    pub const fn kind_text(&self) -> &'static str {
        match self {
            Self::Branch { .. } => BRANCH,
            Self::LastCommit => LAST_COMMIT,
            Self::LastTurn => LAST_TURN,
        }
    }

    /// The base of a stored kind, with the branch picked in each checkout for Branch; the
    /// branches mean nothing to the other kinds.
    pub fn from_parts(
        kind: &str,
        branches: BTreeMap<CheckoutId, String>,
    ) -> Result<Self, UnknownName> {
        match kind {
            BRANCH => Ok(Self::Branch { branches }),
            LAST_COMMIT => Ok(Self::LastCommit),
            LAST_TURN => Ok(Self::LastTurn),
            _ => Err(UnknownName {
                kind: "DiffBase",
                value: kind.to_owned(),
            }),
        }
    }

    /// The key of the "seen" marks made with this base in the checkout (L200): what the person
    /// chose, not the branch it resolves to, so the default branch and the same branch picked by
    /// name are different bases.
    pub fn seen_key(&self, checkout: CheckoutId) -> String {
        match self.branch_for(checkout) {
            Some(branch) => format!("{BRANCH}:{branch}"),
            None => self.kind_text().to_owned(),
        }
    }
}

#[cfg(test)]
#[path = "diff_base_tests.rs"]
mod tests;
