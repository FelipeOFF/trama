//! The markdown that the transcript renders while the person types.
//!
//! A line-based reading of the text into decorations, with byte ranges into it. The view hides
//! markers, styles content and swaps whole lines for blocks from these ranges.

use std::ops::Range;
use std::path::{Path, PathBuf};

/// One piece of markdown found in the text. Every range is a byte range into the parsed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decoration {
    /// A `#` heading: the whole line, the `#`s with the space after them, and the level.
    Heading {
        line: Range<usize>,
        marker: Range<usize>,
        level: u8,
    },
    /// `**content**`.
    Strong {
        span: Range<usize>,
        content: Range<usize>,
    },
    /// `*content*`.
    Emphasis {
        span: Range<usize>,
        content: Range<usize>,
    },
    /// `` `content` ``.
    Code {
        span: Range<usize>,
        content: Range<usize>,
    },
    /// `[text](url)`.
    Link {
        span: Range<usize>,
        text: Range<usize>,
        url: Range<usize>,
    },
    /// The `- ` or `* ` that opens a list item.
    Bullet { marker: Range<usize> },
    /// A line that holds only `![alt](source)`.
    Image {
        line: Range<usize>,
        alt: Range<usize>,
        source: Range<usize>,
    },
    /// A line that holds only `[label](attachment://id)`: a text the person attached (L40).
    Attachment {
        line: Range<usize>,
        label: Range<usize>,
    },
    /// A fenced code block: the lines from the opening fence to the closing one, the language the
    /// fence names (empty without one) and the code between the fences.
    CodeBlock {
        lines: Range<usize>,
        language: String,
        code: Range<usize>,
    },
    /// A table: its lines, from the header to the last row, and the cells of each row, the header
    /// first and without the separator line.
    Table {
        lines: Range<usize>,
        rows: Vec<Vec<String>>,
    },
    /// A display formula: its lines, from `$$` (or `\[`) to `$$` (or `\]`), and its LaTeX. As
    /// in the reference, only these blocks are drawn; a `$` inside a line stays text.
    Math {
        lines: Range<usize>,
        formula: Range<usize>,
    },
}

/// Reads `text` line by line and returns its decorations in text order.
pub fn decorations(text: &str) -> Vec<Decoration> {
    decorations_in(text, 0..text.len())
}

/// The HTTP(S) destination of the markdown link that contains the caret.
pub fn web_link_at(text: &str, caret: usize) -> Option<&str> {
    link_at(text, caret).filter(|target| is_web_link(target))
}

pub(crate) fn is_web_link(target: &str) -> bool {
    target.starts_with("https://") || target.starts_with("http://")
}

pub(crate) fn link_at(text: &str, caret: usize) -> Option<&str> {
    decorations(text)
        .into_iter()
        .find_map(|decoration| match decoration {
            Decoration::Link { span, url, .. } if span.contains(&caret) => Some(&text[url]),
            _ => None,
        })
}

/// Resolves a relative Markdown link to a regular file inside the current checkout.
pub fn checkout_file_url(root: &Path, target: &str) -> Option<url::Url> {
    if !Path::new(target).is_relative() || url::Url::parse(target).is_ok() {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let base = url::Url::from_directory_path(&root).ok()?;
    let file = base.join(target).ok()?.to_file_path().ok()?;
    file_url_in_checkout(&root, &file)
}

/// A link to a file of a checkout, as the file tabs open it (#200): the path relative to the
/// checkout and the row of its `#L42` anchor, counted from zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLink {
    pub path: PathBuf,
    pub row: Option<u32>,
}

/// Resolves a relative Markdown link against the checkout, without asking the disk whether the
/// file is there: a file that is gone opens in a tab that says so. A link that leaves the checkout
/// gives none.
pub fn checkout_link(root: &Path, target: &str) -> Option<FileLink> {
    if !Path::new(target).is_relative() || url::Url::parse(target).is_ok() {
        return None;
    }
    let base = url::Url::from_directory_path(root).ok()?;
    let url = base.join(target).ok()?;
    let path = url
        .to_file_path()
        .ok()?
        .strip_prefix(root)
        .ok()?
        .to_path_buf();
    if path.as_os_str().is_empty() {
        return None;
    }
    Some(FileLink {
        path,
        row: url.fragment().and_then(anchor_row),
    })
}

/// The local link of a checkout's file, `worktree://<checkout>/<path>#L42` (L137): the checkout's
/// id and the file.
pub fn worktree_link(target: &str) -> Option<(&str, FileLink)> {
    let rest = target.strip_prefix(WORKTREE_SCHEME)?;
    let (checkout, rest) = rest.split_once('/')?;
    let (path, fragment) = match rest.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (rest, None),
    };
    let path = PathBuf::from(percent_decoded(path)?);
    if checkout.is_empty() || path.as_os_str().is_empty() {
        return None;
    }
    Some((
        checkout,
        FileLink {
            path,
            row: fragment.and_then(anchor_row),
        },
    ))
}

const WORKTREE_SCHEME: &str = "worktree://";

/// The row of an anchor `L42`, `L42C7` or `L42-L48`, counted from zero.
fn anchor_row(fragment: &str) -> Option<u32> {
    let digits = fragment.strip_prefix('L')?;
    let end = digits
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(digits.len());
    let line: u32 = digits[..end].parse().ok()?;
    Some(line.saturating_sub(1))
}

/// The text without its `%XX` escapes, or none when one does not hold a byte of UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(after.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

fn file_url_in_checkout(root: &Path, file: &Path) -> Option<url::Url> {
    let file = file.canonicalize().ok()?;
    if !file.starts_with(root) || !file.is_file() {
        return None;
    }
    url::Url::from_file_path(file).ok()
}

fn decorations_in(text: &str, section: Range<usize>) -> Vec<Decoration> {
    let lines = lines(&text[section.clone()], section.start);
    let mut found = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let (start, line) = lines[index];
        if let Some((block, next)) = code_block(section.end, &lines, index) {
            found.push(block);
            index = next;
        } else if let Some((formula, next)) = math_block(&lines, index) {
            found.push(formula);
            index = next;
        } else if let Some((table, next)) = table(&lines, index) {
            found.push(table);
            index = next;
        } else {
            line_decorations(line, start, &mut found);
            index += 1;
        }
    }
    found
}

/// Each line with the offset where it starts.
fn lines(text: &str, mut start: usize) -> Vec<(usize, &str)> {
    text.split('\n')
        .map(|line| {
            let at = start;
            start += line.len() + 1;
            (at, line)
        })
        .collect()
}

/// A fenced code block that opens at the line, and the line after it. A fence that never closes
/// runs to the end of the text, as one being typed.
fn code_block(end: usize, lines: &[(usize, &str)], index: usize) -> Option<(Decoration, usize)> {
    let (start, line) = lines[index];
    let (marker, width, info) = code_fence(line)?;
    if marker == b'`' && info.contains('`') {
        return None;
    }
    let language = info.trim().to_owned();
    let code_start = (start + line.len() + 1).min(end);
    let close = lines[index + 1..]
        .iter()
        .position(|(_, line)| {
            code_fence(line).is_some_and(|(character, count, rest)| {
                character == marker && count >= width && rest.trim().is_empty()
            })
        })
        .map(|offset| index + 1 + offset);
    let (code_end, end, next) = match close {
        Some(close) => {
            let (close_start, close_line) = lines[close];
            (
                close_start.saturating_sub(1).max(code_start),
                close_start + close_line.len(),
                close + 1,
            )
        }
        None => (end, end, lines.len()),
    };
    Some((
        Decoration::CodeBlock {
            lines: start..end,
            language,
            code: code_start..code_end,
        },
        next,
    ))
}

/// A Markdown fence starts with three or more matching markers after at most three spaces.
fn code_fence(line: &str) -> Option<(u8, usize, &str)> {
    let fence = line.trim_start_matches(' ');
    let marker = *fence.as_bytes().first()?;
    if line.len() - fence.len() > 3 || !matches!(marker, b'`' | b'~') {
        return None;
    }
    let width = fence.bytes().take_while(|&byte| byte == marker).count();
    (width >= 3).then(|| (marker, width, &fence[width..]))
}

/// The delimiters of a display formula: `$$ … $$` and `\[ … \]`.
const MATH_DELIMITERS: [(&str, &str); 2] = [("$$", "$$"), ("\\[", "\\]")];

/// A display formula that opens at the line, and the line after it: on one line, as
/// `$$ x $$`, or from a line with only the opening delimiter to one with only the closing one.
/// A formula that never closes stays text.
fn math_block(lines: &[(usize, &str)], index: usize) -> Option<(Decoration, usize)> {
    let (start, line) = lines[index];
    let trimmed = line.trim();
    let indent = line.len() - line.trim_start().len();
    let (open, close) = MATH_DELIMITERS
        .into_iter()
        .find(|(open, _)| trimmed.starts_with(open))?;
    if trimmed == open {
        let last = lines[index + 1..]
            .iter()
            .position(|(_, line)| line.trim() == close)
            .map(|offset| index + 1 + offset)?;
        let (close_start, close_line) = lines[last];
        let formula_start = start + line.len() + 1;
        let formula = formula_start..close_start.saturating_sub(1).max(formula_start);
        return Some((
            Decoration::Math {
                lines: start..close_start + close_line.len(),
                formula,
            },
            last + 1,
        ));
    }
    let inner = trimmed.strip_prefix(open)?.strip_suffix(close)?;
    let content = inner.trim();
    if content.is_empty() {
        return None;
    }
    let content_start = start + indent + open.len() + (inner.len() - inner.trim_start().len());
    Some((
        Decoration::Math {
            lines: start..start + line.len(),
            formula: content_start..content_start + content.len(),
        },
        index + 1,
    ))
}

/// A table that starts at the line: a `|` header, a separator of dashes, and the `|` rows after
/// them.
fn table(lines: &[(usize, &str)], index: usize) -> Option<(Decoration, usize)> {
    let (start, header) = lines[index];
    let (_, separator) = *lines.get(index + 1)?;
    if !is_row(header) || !is_separator(separator) {
        return None;
    }
    let mut rows = vec![cells(header)];
    let mut next = index + 2;
    while let Some((_, line)) = lines.get(next).filter(|(_, line)| is_row(line)) {
        rows.push(cells(line));
        next += 1;
    }
    let (last_start, last) = lines[next - 1];
    Some((
        Decoration::Table {
            lines: start..last_start + last.len(),
            rows,
        },
        next,
    ))
}

fn is_row(line: &str) -> bool {
    let line = line.trim();
    line.len() > 1 && line.starts_with('|')
}

fn is_separator(line: &str) -> bool {
    is_row(line)
        && line.contains('-')
        && line
            .trim()
            .chars()
            .all(|character| matches!(character, '|' | '-' | ':' | ' '))
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|cell| cell.trim().to_owned()).collect()
}

fn line_decorations(line: &str, start: usize, found: &mut Vec<Decoration>) {
    if let Some(image) = image(line, start) {
        found.push(image);
    } else if let Some(attachment) = attachment(line, start) {
        found.push(attachment);
    } else if let Some(heading) = heading(line, start) {
        found.push(heading);
    } else if line.starts_with("- ") || line.starts_with("* ") {
        found.push(Decoration::Bullet {
            marker: start..start + 2,
        });
        inline(&line[2..], start + 2, found);
    } else {
        inline(line, start, found);
    }
}

fn heading(line: &str, start: usize) -> Option<Decoration> {
    let level = line.bytes().take_while(|&byte| byte == b'#').count();
    let marker_end = level + 1;
    if !(1..=6).contains(&level) || line.as_bytes().get(level) != Some(&b' ') {
        return None;
    }
    Some(Decoration::Heading {
        line: start..start + line.len(),
        marker: start..start + marker_end,
        level: u8::try_from(level).ok()?,
    })
}

fn image(line: &str, start: usize) -> Option<Decoration> {
    let rest = line.strip_prefix("![")?.strip_suffix(')')?;
    let (alt, source) = rest.split_once("](")?;
    let alt_start = start + 2;
    let source_start = alt_start + alt.len() + 2;
    Some(Decoration::Image {
        line: start..start + line.len(),
        alt: alt_start..alt_start + alt.len(),
        source: source_start..source_start + source.len(),
    })
}

fn attachment(line: &str, start: usize) -> Option<Decoration> {
    let rest = line.strip_prefix('[')?.strip_suffix(')')?;
    let (label, source) = rest.split_once("](")?;
    source.strip_prefix(crate::composer::ATTACHMENT_SCHEME)?;
    let label_start = start + 1;
    Some(Decoration::Attachment {
        line: start..start + line.len(),
        label: label_start..label_start + label.len(),
    })
}

/// Builds the decoration of one kind of inline span from its span and content.
type SpanKind = fn(Range<usize>, Range<usize>) -> Decoration;

/// Inline spans: `**strong**`, `*emphasis*`, `` `code` `` and `[links](url)`. An unclosed marker
/// stays text.
fn inline(text: &str, start: usize, found: &mut Vec<Decoration>) {
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with("![") {
            // An image inside a line is not a link; the line of its own is the image.
            index += 2;
            continue;
        }
        if let Some(length) = link(rest, start + index, found) {
            index += length;
            continue;
        }
        let (marker, kind): (&str, SpanKind) = if rest.starts_with("**") {
            ("**", |span, content| Decoration::Strong { span, content })
        } else if rest.starts_with('*') {
            ("*", |span, content| Decoration::Emphasis { span, content })
        } else if rest.starts_with('`') {
            ("`", |span, content| Decoration::Code { span, content })
        } else {
            index += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let body = &rest[marker.len()..];
        match body.find(marker).filter(|&length| length > 0) {
            Some(length) => {
                let span_start = start + index;
                let content_start = span_start + marker.len();
                let content_end = content_start + length;
                found.push(kind(
                    span_start..content_end + marker.len(),
                    content_start..content_end,
                ));
                index += marker.len() * 2 + length;
            }
            None => index += marker.len(),
        }
    }
}

/// A `[text](url)` at the start of `rest`, which starts at `at`: pushes it and gives its length.
fn link(rest: &str, at: usize, found: &mut Vec<Decoration>) -> Option<usize> {
    let body = rest.strip_prefix('[')?;
    let text_end = body.find("](")?;
    let after = &body[text_end + 2..];
    let url_end = after.find(')')?;
    if text_end == 0 || url_end == 0 || body[..text_end].contains('[') {
        return None;
    }
    let text = at + 1..at + 1 + text_end;
    let url = text.end + 2..text.end + 2 + url_end;
    found.push(Decoration::Link {
        span: at..url.end + 1,
        text,
        url: url.clone(),
    });
    Some(url.end + 1 - at)
}

/// A heading shown in its rendered form: the line it replaces, its text and its level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedHeading {
    pub line: Range<usize>,
    pub text: Range<usize>,
    pub level: u8,
}

/// A fenced code block shown rendered: the lines it replaces, the fence's language and the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedCode {
    pub lines: Range<usize>,
    pub language: String,
    pub code: Range<usize>,
}

/// A display formula shown drawn: the lines it replaces and its LaTeX.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedMath {
    pub lines: Range<usize>,
    pub formula: Range<usize>,
}

/// A table shown rendered: the lines it replaces and the cells, the header row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedTable {
    pub lines: Range<usize>,
    pub rows: Vec<Vec<String>>,
}

/// How to show the text with the caret at a byte offset.
///
/// The line under the caret keeps its markers and shows a heading as bold source; every other line
/// is rendered. A code block or a table with the caret inside shows its source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    /// Where the caret's line starts.
    pub caret_line: usize,
    pub strong: Vec<Range<usize>>,
    pub emphasis: Vec<Range<usize>>,
    pub code: Vec<Range<usize>>,
    /// The text of the links.
    pub links: Vec<Range<usize>>,
    /// Heading lines under the caret, shown as bold source.
    pub raw_headings: Vec<Range<usize>>,
    /// Markers to hide.
    pub hidden: Vec<Range<usize>>,
    /// List markers to show as a bullet.
    pub bullets: Vec<Range<usize>>,
    pub headings: Vec<RenderedHeading>,
    /// Image lines, shown as the image.
    pub images: Vec<Range<usize>>,
    /// Attachment lines, shown as a chip with the label: the line and the label.
    pub attachments: Vec<(Range<usize>, Range<usize>)>,
    pub code_blocks: Vec<RenderedCode>,
    pub tables: Vec<RenderedTable>,
    /// Display formulas, drawn.
    pub formulas: Vec<RenderedMath>,
}

/// Whether the line is an item of a Markdown list, as the reference's `shift_list_items` reads
/// it: after the indentation and any `>` of a quote, a `-` or a number with a `.`, then a space.
pub fn is_list_item(line: &str) -> bool {
    let rest = line.trim_start_matches([' ', '\t', '>']);
    let marker = rest.strip_prefix('-').or_else(|| {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (digits > 0)
            .then(|| rest[digits..].strip_prefix('.'))
            .flatten()
    });
    marker.is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t']))
}

/// What ↩ does on a line of a Markdown list or quote (#202), as the reference's
/// `insert_newline`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Continuation {
    /// Not a list item nor a quote: a plain new line.
    None,
    /// The new line starts with this: the indentation and the next marker, or the quote.
    Prefix(String),
    /// An empty item: its marker goes, and the list ends.
    End {
        /// The bytes of the line, from its start, that the marker took.
        marker: usize,
    },
}

/// The continuation of the whole line.
///
/// After the indentation, a `-`, `+` or `*` repeats, a number with a `.` goes up by one, and a
/// task box (`[ ]`, `[x]`) starts again unchecked; without a list marker, a line of a quote
/// continues the quote.
pub fn list_continuation(line: &str) -> Continuation {
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let rest = &line[indent.len()..];
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (marker, after) = if let Some(after) = rest.strip_prefix(['-', '+', '*']) {
        (rest[..1].to_owned(), after)
    } else if let Some(after) = (digits > 0)
        .then(|| rest[digits..].strip_prefix('.'))
        .flatten()
    {
        let number: u64 = rest[..digits].parse().unwrap_or(0);
        (format!("{}.", number.saturating_add(1)), after)
    } else {
        return quote_continuation(line, indent.len());
    };
    let Some(after) = after.strip_prefix(' ') else {
        return if after.is_empty() {
            Continuation::End { marker: line.len() }
        } else {
            quote_continuation(line, indent.len())
        };
    };
    let task = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|task| after.strip_prefix(task));
    let content = task.unwrap_or(after);
    if content.trim().is_empty() {
        return Continuation::End { marker: line.len() };
    }
    let task = if task.is_some() { "[ ] " } else { "" };
    Continuation::Prefix(format!("{indent}{marker} {task}"))
}

/// A line of a quote continues with its `>`s.
fn quote_continuation(line: &str, indent: usize) -> Continuation {
    let mut at = indent;
    while let Some(rest) = line[at..].strip_prefix('>') {
        at = line.len() - rest.trim_start_matches(' ').len();
    }
    if at == indent {
        Continuation::None
    } else if line[at..].trim().is_empty() {
        Continuation::End { marker: line.len() }
    } else {
        Continuation::Prefix(line[..at].to_owned())
    }
}

pub fn preview(text: &str, caret: usize) -> Preview {
    preview_outside(text, caret, &[])
}

pub(crate) fn caret_line(text: &str, caret: usize) -> usize {
    text.get(..caret)
        .unwrap_or(text)
        .rfind('\n')
        .map_or(0, |index| index + 1)
}

/// The code of the fenced block, in one of the sections, whose code holds the range.
pub(crate) fn code_block_around(
    text: &str,
    sections: impl IntoIterator<Item = Range<usize>>,
    range: &Range<usize>,
) -> Option<Range<usize>> {
    sections
        .into_iter()
        .filter(|section| section.start <= range.start && range.end <= section.end)
        .flat_map(|section| decorations_in(text, section))
        .find_map(|decoration| match decoration {
            Decoration::CodeBlock { code, .. }
                if code.start <= range.start && range.end <= code.end =>
            {
                Some(code)
            }
            _ => None,
        })
}

/// Parses each message and the draft independently so an unfinished fence stays in its message.
pub fn preview_sections(
    text: &str,
    caret: usize,
    sections: impl IntoIterator<Item = Range<usize>>,
) -> Preview {
    preview_document(text, caret, sections, 0..text.len())
}

/// As [`preview_sections`], with the part of the text the person edits: a Mermaid diagram
/// outside it stays drawn with the caret on it, as the reference's, where ↩ moves to its nodes
/// (#176).
pub fn preview_document(
    text: &str,
    caret: usize,
    sections: impl IntoIterator<Item = Range<usize>>,
    editable: Range<usize>,
) -> Preview {
    let (diagrams, others): (Vec<_>, Vec<_>) = sections
        .into_iter()
        .flat_map(|section| decorations_in(text, section))
        .partition(|decoration| is_read_only_diagram(decoration, &editable));
    let mut plan = build_preview(text, caret, others);
    for diagram in diagrams {
        plan.add_block(diagram, false);
    }
    plan.code_blocks.sort_by_key(|block| block.lines.start);
    plan
}

fn is_read_only_diagram(decoration: &Decoration, editable: &Range<usize>) -> bool {
    matches!(
        decoration,
        Decoration::CodeBlock { lines, language, .. }
            if crate::drawing::is_mermaid(language) && lines.end <= editable.start
    )
}

/// The preview of the text, leaving out the markdown that starts inside the `opaque` ranges, such
/// as lines the view swaps for blocks of its own.
pub fn preview_outside(text: &str, caret: usize, opaque: &[Range<usize>]) -> Preview {
    build_preview(
        text,
        caret,
        decorations(text).into_iter().filter(|decoration| {
            let start = extent_of(decoration).start;
            !opaque.iter().any(|range| range.contains(&start))
        }),
    )
}

fn build_preview(
    text: &str,
    caret: usize,
    decorations: impl IntoIterator<Item = Decoration>,
) -> Preview {
    let caret_line = caret_line(text, caret);
    let caret_end = text[caret_line..]
        .find('\n')
        .map_or(text.len(), |index| caret_line + index);
    let mut plan = Preview {
        caret_line,
        ..Preview::default()
    };
    for decoration in decorations {
        let extent = extent_of(&decoration);
        let editing = extent.start <= caret_end && caret_line <= extent.end;
        plan.add(decoration, editing);
    }
    plan
}

/// The text a decoration covers, for the caret: its first byte to its last.
fn extent_of(decoration: &Decoration) -> Range<usize> {
    match decoration {
        Decoration::Heading { line, .. }
        | Decoration::Image { line, .. }
        | Decoration::Attachment { line, .. } => line.start..line.start,
        Decoration::Strong { span, .. }
        | Decoration::Emphasis { span, .. }
        | Decoration::Code { span, .. }
        | Decoration::Link { span, .. } => span.start..span.start,
        Decoration::Bullet { marker } => marker.start..marker.start,
        Decoration::CodeBlock { lines, .. }
        | Decoration::Table { lines, .. }
        | Decoration::Math { lines, .. } => lines.clone(),
    }
}

impl Preview {
    fn add(&mut self, decoration: Decoration, editing: bool) {
        match decoration {
            Decoration::Heading { line, .. } if editing => self.raw_headings.push(line),
            Decoration::Heading {
                line,
                marker,
                level,
            } => self.headings.push(RenderedHeading {
                text: marker.end..line.end,
                line,
                level,
            }),
            Decoration::Strong { span, content } => {
                self.span(span, content, editing, |plan| &mut plan.strong);
            }
            Decoration::Emphasis { span, content } => {
                self.span(span, content, editing, |plan| &mut plan.emphasis);
            }
            Decoration::Code { span, content } => {
                self.span(span, content, editing, |plan| &mut plan.code);
            }
            Decoration::Link { span, text, .. } => {
                self.span(span, text, editing, |plan| &mut plan.links);
            }
            block => self.add_block(block, editing),
        }
    }

    /// Adds a decoration that takes lines of its own or opens one.
    fn add_block(&mut self, decoration: Decoration, editing: bool) {
        match decoration {
            Decoration::Bullet { .. } | Decoration::Table { .. } | Decoration::Math { .. }
                if editing => {}
            Decoration::Bullet { marker } => self.bullets.push(marker),
            Decoration::Image { line, .. } => self.images.push(line),
            Decoration::Attachment { line, label } => self.attachments.push((line, label)),
            Decoration::CodeBlock { code, .. } if editing => self.code.push(code),
            Decoration::CodeBlock {
                lines,
                language,
                code,
            } => self.code_blocks.push(RenderedCode {
                lines,
                language,
                code,
            }),
            Decoration::Table { lines, rows } => self.tables.push(RenderedTable { lines, rows }),
            Decoration::Math { lines, formula } => {
                self.formulas.push(RenderedMath { lines, formula });
            }
            // `add` takes the headings and the inline spans.
            Decoration::Heading { .. }
            | Decoration::Strong { .. }
            | Decoration::Emphasis { .. }
            | Decoration::Code { .. }
            | Decoration::Link { .. } => {}
        }
    }

    fn span(
        &mut self,
        span: Range<usize>,
        content: Range<usize>,
        editing: bool,
        list: fn(&mut Self) -> &mut Vec<Range<usize>>,
    ) {
        if !editing {
            self.hidden.push(span.start..content.start);
            self.hidden.push(content.end..span.end);
        }
        list(self).push(content);
    }
}
