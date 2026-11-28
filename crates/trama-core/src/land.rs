//! The result of a land thread (#153, L23).
//!
//! The thread the Merge button opens runs the land skill, which ends its last message with a
//! `<land-result>` block. The block goes back to the thread the land thread came from, which
//! shows it.
//!
//! The block is `<land-result outcome="landed|failed" target=… commit=… ci-status=…>`: the values
//! may be quoted with `"` or `'`, or bare, and the tag may close itself or hold text up to
//! `</land-result>`. The reply must end with the complete block. A `landed` block that does not
//! show the change on the target (no target, an invalid commit SHA or unfinished CI) reads as
//! `failed`, with what is missing as the reason (L60).

use std::fmt::Write as _;

use crate::{ThreadId, Timestamp, TurnId};

/// The tag of the block.
pub const LAND_RESULT_TAG: &str = "land-result";

/// Whether the change landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LandOutcome {
    Landed,
    Failed,
}

impl LandOutcome {
    /// The value of `outcome` in the block, and the name the database keeps.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Landed => "landed",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "landed" => Some(Self::Landed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// What a `<land-result>` block says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandReport {
    pub outcome: LandOutcome,
    /// The branch the change went to.
    pub target: Option<String>,
    /// The commit that carries the change.
    pub commit: Option<String>,
    /// The state of CI, such as `passed`, `failed`, `pending` or `none`.
    pub ci_status: Option<String>,
    /// The agent's explanation when the merge failed.
    pub reason: Option<String>,
}

impl LandReport {
    /// The terminal `<land-result>` block of the reply, if it has a known outcome.
    pub fn find(text: &str) -> Option<Self> {
        let opening = format!("<{LAND_RESULT_TAG}");
        let (before, rest) = text.trim_end().rsplit_once(&opening)?;
        if !before.rsplit('\n').next()?.trim().is_empty() {
            return None;
        }
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') {
            return None;
        }
        let (head, tail) = rest.split_once('>')?;
        let (head, body) = match (head.strip_suffix('/'), tail.strip_suffix("</land-result>")) {
            (Some(head), _) if tail.is_empty() => (head, ""),
            (None, Some(body)) => (head, body),
            _ => return None,
        };
        let attributes = attributes(head);
        let value = |name: &str| {
            attributes
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
                .filter(|value| !value.is_empty())
        };
        let outcome = LandOutcome::parse(&value("outcome")?)?;
        let reason = (outcome == LandOutcome::Failed)
            .then(|| failure_reason(before, body))
            .flatten();
        let mut report = Self {
            outcome,
            target: value("target"),
            commit: value("commit"),
            ci_status: value("ci-status"),
            reason,
        };
        if let Some(unconfirmed) = report.unconfirmed_land() {
            report.outcome = LandOutcome::Failed;
            report.reason = Some(unconfirmed);
        }
        Some(report)
    }

    /// Why a `landed` block does not show the change on the target (L60), if it does not: the
    /// land counts only with the target, its commit and finished CI, or, without Git, with no CI.
    fn unconfirmed_land(&self) -> Option<String> {
        if self.outcome != LandOutcome::Landed {
            return None;
        }
        if self.target.is_none() {
            return Some("Reported as landed without a target branch.".to_owned());
        }
        let ci = self.ci_status.as_deref();
        match (&self.commit, ci) {
            (_, None) => Some("Reported as landed without a CI status.".to_owned()),
            (Some(sha), _)
                if !(4..=64).contains(&sha.len())
                    || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
            {
                Some(format!(
                    "Reported as landed with an invalid commit SHA: {sha}."
                ))
            }
            (Some(_), Some("passed" | "none")) | (None, Some("none")) => None,
            (None, Some(_)) => {
                Some("Reported as landed without the commit of the target.".to_owned())
            }
            (Some(_), Some(ci)) => Some(format!("Reported as landed while CI is {ci}.")),
        }
    }

    /// The block, as the skill writes it.
    pub fn block(&self) -> String {
        let mut block = format!("<{LAND_RESULT_TAG} outcome=\"{}\"", self.outcome.as_str());
        for (name, value) in [
            ("target", &self.target),
            ("commit", &self.commit),
            ("ci-status", &self.ci_status),
        ] {
            if let Some(value) = value {
                let _ = write!(block, " {name}=\"{value}\"");
            }
        }
        if let Some(reason) = &self.reason {
            let _ = write!(block, ">{reason}</{LAND_RESULT_TAG}>");
        } else {
            block.push_str(" />");
        }
        block
    }
}

fn failure_reason(before: &str, body: &str) -> Option<String> {
    let reason = body.trim();
    if !reason.is_empty() {
        return Some(reason.to_owned());
    }
    let before = before.trim();
    (!before.is_empty()).then(|| before.to_owned())
}

/// A land thread's result, kept on the thread it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandResult {
    /// The land thread, which may have been deleted since.
    pub land_thread: ThreadId,
    /// The turn of the land thread that ended with the block.
    pub turn: TurnId,
    pub report: LandReport,
    pub at: Timestamp,
}

/// The `name=value` pairs of the inside of a tag.
fn attributes(inside: &str) -> Vec<(&str, String)> {
    let mut found = Vec::new();
    let mut rest = inside.trim_start();
    while let Some(equals) = rest.find('=') {
        let name = rest[..equals].trim();
        let after = rest[equals + 1..].trim_start();
        let (value, next) = if let Some(quote @ ('"' | '\'')) = after.chars().next() {
            let body = &after[1..];
            let close = body.find(quote).unwrap_or(body.len());
            (&body[..close], body.get(close + 1..).unwrap_or(""))
        } else {
            let close = after.find(char::is_whitespace).unwrap_or(after.len());
            (&after[..close], &after[close..])
        };
        let name = name.rsplit(char::is_whitespace).next().unwrap_or(name);
        found.push((name, value.to_owned()));
        rest = next.trim_start();
    }
    found
}

#[cfg(test)]
#[path = "land_tests.rs"]
mod tests;
