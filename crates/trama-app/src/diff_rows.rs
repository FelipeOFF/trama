//! The rows of a file in the unified diff (#206, L149), apart from GPUI.
//!
//! The changed lines show with [`CONTEXT_LINES`] of context around them, and between the excerpts the hidden lines, which the
//! person reveals [`EXPAND_LINES`] at a time from either end, as the reference's `expand-up` and
//! `expand-down`.

use std::ops::Range;

use trama_runtime::{FileDiff, LineOp};

/// The lines of context around each change.
pub const CONTEXT_LINES: usize = 3;
/// The lines one click on "Expand Excerpt" reveals, as the reference's (all of a shorter run).
pub const EXPAND_LINES: usize = 6;

/// What a line of the diff is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// A line both sides have.
    Context,
    /// A line only the working tree has.
    Added,
    /// A line only the base has.
    Deleted,
}

/// A line of the diff, with its numbers on each side, counted from zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// A row of a file's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A line, by its place in the file's [`lines`].
    Line(usize),
    /// Hidden lines, by their places in [`lines`]; `above` when lines come before them, `below`
    /// when lines come after them.
    Gap {
        hidden: Range<usize>,
        above: bool,
        below: bool,
    },
}

/// Every line of the file's diff, in order: the base's and the working tree's merged.
pub fn lines(file: &FileDiff) -> Vec<Line> {
    let mut lines = Vec::new();
    for op in &file.ops {
        match *op {
            LineOp::Equal { old, new, len } => lines.extend((0..len).map(|at| Line {
                kind: LineKind::Context,
                old: Some(old + at),
                new: Some(new + at),
            })),
            LineOp::Delete { old, len } => lines.extend((old..old + len).map(|old| Line {
                kind: LineKind::Deleted,
                old: Some(old),
                new: None,
            })),
            LineOp::Insert { new, len } => lines.extend((new..new + len).map(|new| Line {
                kind: LineKind::Added,
                old: None,
                new: Some(new),
            })),
        }
    }
    lines
}

/// The lines the person revealed in a file, by their places in [`lines`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revealed(Vec<Range<usize>>);

impl Revealed {
    /// Reveals the lines.
    pub fn reveal(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.0.push(range);
        self.0.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(self.0.len());
        for range in self.0.drain(..) {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        self.0 = merged;
    }

    fn contains(&self, index: usize) -> bool {
        self.0.iter().any(|range| range.contains(&index))
    }
}

/// The rows of the lines: each change with its context and the revealed lines, and a gap for each
/// run of the others.
pub fn rows(lines: &[Line], revealed: &Revealed) -> Vec<Row> {
    let mut shown = vec![false; lines.len()];
    for (index, line) in lines.iter().enumerate() {
        if line.kind != LineKind::Context {
            let start = index.saturating_sub(CONTEXT_LINES);
            let end = (index + CONTEXT_LINES + 1).min(lines.len());
            shown[start..end].fill(true);
        }
        if revealed.contains(index) {
            shown[index] = true;
        }
    }
    let mut rows = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if shown[index] {
            rows.push(Row::Line(index));
            index += 1;
            continue;
        }
        let start = index;
        while index < lines.len() && !shown[index] {
            index += 1;
        }
        rows.push(Row::Gap {
            hidden: start..index,
            above: start > 0,
            below: index < lines.len(),
        });
    }
    rows
}

/// The lines "expand up" reveals in a gap: the last ones before the lines below it, or all of a
/// gap at the end of the file.
pub fn expand_up(hidden: &Range<usize>) -> Range<usize> {
    hidden.end.saturating_sub(EXPAND_LINES).max(hidden.start)..hidden.end
}

/// The lines "expand down" reveals in a gap: the first ones after the lines above it.
pub fn expand_down(hidden: &Range<usize>) -> Range<usize> {
    hidden.start..(hidden.start + EXPAND_LINES).min(hidden.end)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use trama_runtime::{FileDiff, Side};

    use super::*;

    fn file(old: &str, new: &str) -> FileDiff {
        trama_runtime::file_diff(
            PathBuf::from("a.txt"),
            Side::Text(old.into()),
            Side::Text(new.into()),
        )
    }

    fn numbered(count: usize) -> String {
        (1..=count).map(|line| line.to_string() + "\n").collect()
    }

    #[test]
    fn a_change_shows_with_three_lines_of_context_and_gaps_around() {
        let old = numbered(20);
        let new = old.replace("10\n", "dez\n");
        let file = file(&old, &new);
        let lines = lines(&file);
        let rows = rows(&lines, &Revealed::default());
        assert_eq!(
            rows.first(),
            Some(&Row::Gap {
                hidden: 0..6,
                above: false,
                below: true
            })
        );
        let shown: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Line(index) => Some(lines[*index]),
                Row::Gap { .. } => None,
            })
            .collect();
        assert_eq!(shown.len(), 8, "3 + deleted + added + 3");
        assert_eq!(shown[0].old, Some(6));
        assert_eq!(shown[3].kind, LineKind::Deleted);
        assert_eq!(shown[4].kind, LineKind::Added);
        assert_eq!(shown[4].new, Some(9));
        assert_eq!(
            rows.last(),
            Some(&Row::Gap {
                hidden: 14..21,
                above: true,
                below: false
            })
        );
    }

    #[test]
    fn close_changes_share_their_context() {
        let old = numbered(12);
        let new = old.replace("3\n", "tres\n").replace("8\n", "oito\n");
        let lines = lines(&file(&old, &new));
        let rows = rows(&lines, &Revealed::default());
        let gaps = rows
            .iter()
            .filter(|row| matches!(row, Row::Gap { .. }))
            .count();
        assert_eq!(gaps, 1, "only the end of the file is hidden");
    }

    #[test]
    fn expanding_a_gap_reveals_lines_from_either_end() {
        let old = numbered(60);
        let new = old.replace("50\n", "cinquenta\n");
        let lines = lines(&file(&old, &new));
        let mut revealed = Revealed::default();
        let Some(Row::Gap { hidden, .. }) = rows(&lines, &revealed).first().cloned() else {
            panic!("the file starts with a gap");
        };
        assert_eq!(hidden, 0..46);

        revealed.reveal(expand_up(&hidden));
        let Some(Row::Gap { hidden, .. }) = rows(&lines, &revealed).first().cloned() else {
            panic!("the gap is smaller");
        };
        assert_eq!(hidden, 0..40);

        revealed.reveal(expand_down(&hidden));
        let rows = rows(&lines, &revealed);
        assert_eq!(rows[0], Row::Line(0));
        assert!(matches!(&rows[6], Row::Gap { hidden, .. } if *hidden == (6..40)));
        assert_eq!(expand_up(&(3..7)), 3..7, "a short run shows whole");
    }

    #[test]
    fn a_new_file_has_only_added_lines() {
        let lines = lines(&file("", "a\nb\n"));
        assert!(lines.iter().all(|line| line.kind == LineKind::Added));
        assert_eq!(rows(&lines, &Revealed::default()).len(), 2);
    }
}
