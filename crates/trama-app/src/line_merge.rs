//! The three-way merge of the file editor (#202, L148), line by line.
//!
//! The version the editor loaded is the base; the person's text and the disk's are the two
//! sides. Changes on
//! different lines are joined; where both sides change the same lines, the disk's version stays,
//! and the person's is kept apart for "Restore my edit".

use std::ops::Range;
use std::time::Duration;

use similar::{Algorithm, DiffOp};

/// How long the diff of a side may take before it settles for a coarser one.
const DIFF_TIMEOUT: Duration = Duration::from_secs(1);

/// The result of the merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// The text the editor shows: both sides joined, with the disk's lines where they overlap.
    pub text: String,
    /// When the sides overlapped, the text with the person's lines there instead: what "Restore
    /// my edit" writes back.
    pub restored: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Mine,
    Disk,
}

/// A run of changed lines of one side: the base lines it replaces and the lines it puts there.
#[derive(Debug)]
struct Hunk<'a> {
    base: Range<usize>,
    lines: &'a [&'a str],
    side: Side,
}

/// Merges the person's text and the disk's, both changed from the base.
pub fn merge(base: &str, mine: &str, disk: &str) -> Merged {
    let base: Vec<&str> = base.split_inclusive('\n').collect();
    let mine: Vec<&str> = mine.split_inclusive('\n').collect();
    let disk: Vec<&str> = disk.split_inclusive('\n').collect();
    let mut hunks = hunks_of(&base, &mine, Side::Mine);
    hunks.extend(hunks_of(&base, &disk, Side::Disk));
    hunks.sort_by_key(|hunk| (hunk.base.start, hunk.base.end));
    let mut text = String::new();
    let mut restored = String::new();
    let mut overlapped = false;
    let mut at = 0;
    for cluster in clusters(&hunks) {
        let region = cluster_range(cluster);
        for line in &base[at..region.start] {
            text.push_str(line);
            restored.push_str(line);
        }
        let ours = apply(&base, region.clone(), cluster, Side::Mine);
        let theirs = apply(&base, region.clone(), cluster, Side::Disk);
        let sides = (
            cluster.iter().any(|hunk| hunk.side == Side::Mine),
            cluster.iter().any(|hunk| hunk.side == Side::Disk),
        );
        match sides {
            (true, false) => {
                text.push_str(&ours);
                restored.push_str(&ours);
            }
            (false, _) => {
                text.push_str(&theirs);
                restored.push_str(&theirs);
            }
            (true, true) => {
                overlapped |= ours != theirs;
                text.push_str(&theirs);
                restored.push_str(&ours);
            }
        }
        at = region.end;
    }
    for line in &base[at..] {
        text.push_str(line);
        restored.push_str(line);
    }
    Merged {
        text,
        restored: overlapped.then_some(restored),
    }
}

/// The changed runs of one side against the base.
fn hunks_of<'a>(base: &[&str], side: &'a [&'a str], which: Side) -> Vec<Hunk<'a>> {
    let mut hunks: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for op in diff(base, side) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        match hunks.last_mut() {
            Some((last_old, last_new))
                if last_old.end == old.start && last_new.end == new.start =>
            {
                last_old.end = old.end;
                last_new.end = new.end;
            }
            _ => hunks.push((old, new)),
        }
    }
    let mut changes = Vec::new();
    for (old, new) in hunks {
        if old.len() == new.len() {
            // A run of replacements can overlap in just one of its lines.
            changes.extend(old.zip(new).map(|(from, to)| Hunk {
                base: from..from + 1,
                lines: &side[to..=to],
                side: which,
            }));
        } else {
            changes.push(Hunk {
                base: old,
                lines: &side[new],
                side: which,
            });
        }
    }
    changes
}

pub(crate) fn diff(base: &[&str], side: &[&str]) -> Vec<DiffOp> {
    let deadline = std::time::Instant::now() + DIFF_TIMEOUT;
    similar::capture_diff_slices_deadline(Algorithm::Myers, base, side, Some(deadline))
}

/// Whether two changed runs touch the same base lines: they share a line, one inserts inside the
/// other, or both insert at the same place.
const fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    match (a.start == a.end, b.start == b.end) {
        (true, true) => a.start == b.start,
        (true, false) => inside(a.start, b),
        (false, true) => inside(b.start, a),
        (false, false) => a.start < b.end && b.start < a.end,
    }
}

/// Whether the line is strictly inside the range: past its first line and before its end.
const fn inside(line: usize, range: &Range<usize>) -> bool {
    range.start < line && line < range.end
}

/// The hunks, sorted by their base lines, grouped where they overlap.
fn clusters<'h, 'a>(hunks: &'h [Hunk<'a>]) -> Vec<&'h [Hunk<'a>]> {
    let mut clusters = Vec::new();
    let mut start = 0;
    let mut range: Option<Range<usize>> = None;
    for (index, hunk) in hunks.iter().enumerate() {
        match &mut range {
            Some(current) if overlap(current, &hunk.base) => {
                current.end = current.end.max(hunk.base.end);
            }
            _ => {
                if range.is_some() {
                    clusters.push(&hunks[start..index]);
                }
                start = index;
                range = Some(hunk.base.clone());
            }
        }
    }
    if range.is_some() {
        clusters.push(&hunks[start..]);
    }
    clusters
}

fn cluster_range(cluster: &[Hunk<'_>]) -> Range<usize> {
    let start = cluster
        .iter()
        .map(|hunk| hunk.base.start)
        .min()
        .unwrap_or(0);
    let end = cluster
        .iter()
        .map(|hunk| hunk.base.end)
        .max()
        .unwrap_or(start);
    start..end
}

/// The base lines of the region with one side's changes in it.
fn apply(base: &[&str], region: Range<usize>, cluster: &[Hunk<'_>], side: Side) -> String {
    let mut text = String::new();
    let mut at = region.start;
    for hunk in cluster.iter().filter(|hunk| hunk.side == side) {
        base[at..hunk.base.start]
            .iter()
            .for_each(|line| text.push_str(line));
        hunk.lines.iter().for_each(|line| text.push_str(line));
        at = hunk.base.end;
    }
    base[at..region.end]
        .iter()
        .for_each(|line| text.push_str(line));
    text
}

#[cfg(test)]
#[path = "line_merge_tests.rs"]
mod tests;
