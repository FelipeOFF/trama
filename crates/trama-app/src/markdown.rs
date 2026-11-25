//! The markdown that the transcript renders while the person types.
//!
//! A line-based reading of the text into decorations, with byte ranges into it. The view hides
//! markers, styles content and swaps whole lines for blocks from these ranges.

use std::ops::Range;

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
    /// The `- ` or `* ` that opens a list item.
    Bullet { marker: Range<usize> },
    /// A line that holds only `![alt](source)`.
    Image {
        line: Range<usize>,
        alt: Range<usize>,
        source: Range<usize>,
    },
}

/// Reads `text` line by line and returns its decorations in text order.
pub fn decorations(text: &str) -> Vec<Decoration> {
    let mut found = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        line_decorations(line, start, &mut found);
        start += line.len() + 1;
    }
    found
}

fn line_decorations(line: &str, start: usize, found: &mut Vec<Decoration>) {
    if let Some(image) = image(line, start) {
        found.push(image);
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

/// Builds the decoration of one kind of inline span from its span and content.
type SpanKind = fn(Range<usize>, Range<usize>) -> Decoration;

/// Inline spans: `**strong**`, `*emphasis*` and `` `code` ``. An unclosed marker stays text.
fn inline(text: &str, start: usize, found: &mut Vec<Decoration>) {
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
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

/// A heading shown in its rendered form: the line it replaces, its text and its level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedHeading {
    pub line: Range<usize>,
    pub text: Range<usize>,
    pub level: u8,
}

/// How to show the text with the caret at a byte offset. The line under the caret keeps its
/// markers and shows a heading as bold source; every other line is rendered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    /// Where the caret's line starts.
    pub caret_line: usize,
    pub strong: Vec<Range<usize>>,
    pub emphasis: Vec<Range<usize>>,
    pub code: Vec<Range<usize>>,
    /// Heading lines under the caret, shown as bold source.
    pub raw_headings: Vec<Range<usize>>,
    /// Markers to hide.
    pub hidden: Vec<Range<usize>>,
    /// List markers to show as a bullet.
    pub bullets: Vec<Range<usize>>,
    pub headings: Vec<RenderedHeading>,
    /// Image lines, shown as the image.
    pub images: Vec<Range<usize>>,
}

pub fn preview(text: &str, caret: usize) -> Preview {
    let before = text.get(..caret).unwrap_or(text);
    let caret_line = before.rfind('\n').map_or(0, |index| index + 1);
    let caret_end = text[caret_line..]
        .find('\n')
        .map_or(text.len(), |index| caret_line + index);
    let mut plan = Preview {
        caret_line,
        ..Preview::default()
    };
    for decoration in decorations(text) {
        let editing = (caret_line..=caret_end).contains(&start_of(&decoration));
        plan.add(decoration, editing);
    }
    plan
}

const fn start_of(decoration: &Decoration) -> usize {
    match decoration {
        Decoration::Heading { line, .. } | Decoration::Image { line, .. } => line.start,
        Decoration::Strong { span, .. }
        | Decoration::Emphasis { span, .. }
        | Decoration::Code { span, .. } => span.start,
        Decoration::Bullet { marker } => marker.start,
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
            Decoration::Bullet { .. } if editing => {}
            Decoration::Bullet { marker } => self.bullets.push(marker),
            Decoration::Image { line, .. } => self.images.push(line),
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
