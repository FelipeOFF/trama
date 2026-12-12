//! Where a comment on a file or on the review diff is (#208, L138), as the reference's file and diff
//! comments: the file, the selection from its start to its end, and the lines it is on, which the
//! agent reads numbered, each with its status prefix (` `, or `+` and `-` in the diff) and the
//! selection in `<quote>` on each line. As the reference, the lines around the selection do not go,
//! and a selection longer than [`CONTEXT_WINDOW`] leaves its middle out.

use std::fmt::Write as _;
use std::ops::Range;

use serde::{Deserialize, Serialize};

/// How many bytes of the selected lines the agent reads, as the reference's window.
pub const CONTEXT_WINDOW: usize = 4096;
const LINE_BUDGET: usize = CONTEXT_WINDOW / 2 - 64;

/// A position in a file: its line, counted from one, and its column, in UTF-8 bytes counted from
/// one, as the reference captures the ends of a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TextPoint {
    pub line: u32,
    pub column: u32,
}

impl TextPoint {
    pub const fn new(line: u32, column: u32) -> Self {
        Self { line, column }
    }
}

/// A line of the excerpt: its number and, in the diff, its prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcerptLine {
    /// The line's number in its side of the file, counted from one.
    pub number: u32,
    /// `+`, `-` or ` ` for a line of the diff; none for a line of a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<char>,
    /// The line's text, without its line break.
    pub text: String,
    /// Whether the selection is on the line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    /// The selection within the redacted line when its byte positions changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_selection: Option<Range<usize>>,
}

/// The excerpt of a file or of the review diff that a comment is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileExcerpt {
    /// The root of the checkout the file is in, which the tab that shows it has.
    pub root: String,
    /// The file's path in its checkout, as `<file>` names it.
    pub path: String,
    /// The base of the diff the comment was made on, as its seen key names it (`last_commit`,
    /// `branch`, …); none for a comment on the file itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// Where the selection starts.
    pub start: TextPoint,
    /// Where the selection ends, past its last byte.
    pub end: TextPoint,
    /// The lines the selection is on.
    pub lines: Vec<ExcerptLine>,
}

impl FileExcerpt {
    /// The excerpt of the file whose text is `text` at the bytes `selected`, and the selected text.
    pub fn of_file(
        root: impl Into<String>,
        path: impl Into<String>,
        text: &str,
        selected: Range<usize>,
    ) -> (Self, String) {
        let start = point_at(text, selected.start);
        let end = point_at(text, selected.end);
        let last = last_line(start, end);
        let lines = text
            .split('\n')
            .zip(1..)
            .take_while(|(_, number)| *number <= last)
            .filter(|(_, number)| *number >= start.line)
            .map(|(line, number)| ExcerptLine {
                number,
                prefix: None,
                text: line.strip_suffix('\r').unwrap_or(line).to_owned(),
                selected: true,
                model_selection: None,
            })
            .collect();
        let excerpt = Self {
            root: root.into(),
            path: path.into(),
            diff: None,
            start,
            end,
            lines,
        };
        (excerpt, text[selected].to_owned())
    }

    /// The numbers of the lines the selection is on.
    pub fn selected_numbers(&self) -> Vec<u32> {
        self.lines
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.number)
            .collect()
    }

    /// The `<context>` the agent reads: for a file, where the selection was captured; then each
    /// line with its prefix and number, and the selected part of it in `<quote>`.
    pub fn model_context(&self) -> String {
        let mut text = String::new();
        if self.diff.is_none() {
            let _ = writeln!(
                text,
                "Captured selection: {}:{} to {}:{} (end exclusive; 1-based lines and UTF-8 byte columns).",
                self.start.line, self.start.column, self.end.line, self.end.column,
            );
        }
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|line| self.model_line(line))
            .collect();
        text.push_str(&window(&lines).join("\n"));
        text
    }

    fn model_line(&self, line: &ExcerptLine) -> String {
        let prefix = line.prefix.unwrap_or(' ');
        let mut shown = format!("{prefix}{:>5} ", line.number);
        let Some(quoted) = self.selection_on(line) else {
            shown.push_str(&shortened(&line.text, LINE_BUDGET, "omitted-context"));
            return shown;
        };
        let piece = |range: Range<usize>| line.text.get(range).unwrap_or_default();
        let before = piece(0..quoted.start);
        let after = piece(quoted.end..line.text.len());
        let selected = piece(quoted);
        let [before, selected, after] = if line.text.len() <= LINE_BUDGET / 5 {
            [before, selected, after].map(escape)
        } else {
            let escaped = [before, selected, after].map(escape);
            if escaped.iter().map(String::len).sum::<usize>() <= LINE_BUDGET {
                escaped
            } else {
                let budget = LINE_BUDGET / 3;
                [
                    shortened(before, budget, "omitted-context"),
                    shortened(selected, budget, "omitted"),
                    shortened(after, budget, "omitted-context"),
                ]
            }
        };
        let _ = write!(shown, "{before}<quote>{selected}</quote>{after}");
        shown
    }

    pub(crate) fn selection_on(&self, line: &ExcerptLine) -> Option<Range<usize>> {
        if !line.selected {
            return None;
        }
        if let Some(selected) = &line.model_selection {
            return Some(selected.clone());
        }
        let len = line.text.len();
        if self.diff.is_some() {
            return Some(0..len);
        }
        let from = if line.number == self.start.line {
            column(self.start).min(len)
        } else {
            0
        };
        let to = if line.number == self.end.line {
            column(self.end).min(len)
        } else {
            len
        };
        Some(from..to.max(from))
    }
}

fn shortened(text: &str, budget: usize, tag: &str) -> String {
    let escaped = escape(text);
    if escaped.len() <= budget {
        return escaped;
    }
    // Escaping a byte can produce up to five bytes. Leave room for the marker as well.
    let edge = (budget - 64) / 10;
    let head = text.floor_char_boundary(edge);
    let tail = text.ceil_char_boundary(text.len() - edge);
    format!(
        "{}<{tag} bytes=\"{}\"/>{}",
        escape(&text[..head]),
        tail - head,
        escape(&text[tail..]),
    )
}

/// The paragraph around the byte at `offset`: its lines between blank lines.
///
/// The range leaves out the paragraph's last line break, and is empty on a blank line. A comment
/// without a selection is about it, as the reference starts its `infer_comment_target` from the
/// caret's paragraph.
pub fn paragraph_at(text: &str, offset: usize) -> Range<usize> {
    let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |found| found + 1);
    let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |found| at + found);
    let blank = |start: usize| text[start..line_end(start)].trim().is_empty();
    let mut start = line_start(offset);
    if blank(start) {
        return offset..offset;
    }
    while start > 0 && !blank(line_start(start - 1)) {
        start = line_start(start - 1);
    }
    let mut end = line_end(offset);
    while end < text.len() && !blank(end + 1) {
        end = line_end(end + 1);
    }
    start..end
}

/// The lines as the agent reads them: all of them while they fit the window, or the first and the
/// last ones that fit, with an `<omitted>` marker that says how much was left out.
fn window(lines: &[String]) -> Vec<String> {
    let size: usize = lines.iter().map(|line| line.len() + 1).sum();
    if size <= CONTEXT_WINDOW {
        return lines.to_vec();
    }
    let half = CONTEXT_WINDOW / 2;
    let mut head = 0;
    let mut used = 0;
    while head < lines.len() && used + lines[head].len() < half {
        used += lines[head].len() + 1;
        head += 1;
    }
    let mut tail = lines.len();
    used = 0;
    while tail > head && used + lines[tail - 1].len() < half {
        used += lines[tail - 1].len() + 1;
        tail -= 1;
    }
    let omitted: usize = lines[head..tail].iter().map(|line| line.len() + 1).sum();
    let mut shown = lines[..head].to_vec();
    shown.push(format!("<omitted bytes=\"{omitted}\"/>"));
    shown.extend_from_slice(&lines[tail..]);
    shown
}

/// The column of the point, from zero.
fn column(point: TextPoint) -> usize {
    usize::try_from(point.column.saturating_sub(1)).unwrap_or(usize::MAX)
}

/// The last line the selection holds: a selection that ends where a line starts holds none of it.
const fn last_line(start: TextPoint, end: TextPoint) -> u32 {
    if end.column == 1 && end.line > start.line {
        end.line - 1
    } else {
        end.line
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The line and column, from one, of the byte at `offset`.
fn point_at(text: &str, offset: usize) -> TextPoint {
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before.rfind('\n').map_or(offset, |at| offset - at - 1) + 1;
    TextPoint::new(
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

#[cfg(test)]
#[path = "comment_file_tests.rs"]
mod tests;
