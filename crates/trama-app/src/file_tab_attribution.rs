//! The attribution highlights of a file tab (#209, L151, L37), as the reference's
//! `AttributionHighlights`: "Show Attribution Highlights" in the "…" menu, only when someone in
//! the Trama wrote a line of the file, colors each line by who wrote it, and a pointer resting on a
//! line shows who wrote it and when.
//!
//! The colors follow the reference's `AttributionColors::assign`: the theme's player colors,
//! skipping the local player's, given in the order each writer first appears in the file, and
//! never the color of the next writer above or below. A line nobody wrote in the Trama, or changed
//! outside it since, has no color. Whether the highlights show is local to the tab, as the
//! reference's `FileDisplayOverrides`, and they start hidden.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use editor::{Anchor, Bias, DisplayPoint, Editor, HighlightKey, display_map::DisplayRow};
use gpui::{Pixels, Point, Task};
use language::Point as TextPoint;
use theme::ActiveTheme as _;
use tokio::sync::broadcast::error::RecvError;
use trama_core::{Clock, SystemClock, ThreadId};
use trama_runtime::{InstanceEvent, LineAuthor, LineWriter};
use ui::prelude::*;

use super::{Content, FileTab};
use crate::style::{self, color};

pub const SHOW_ATTRIBUTION_HIGHLIGHTS: &str = "Show Attribution Highlights";
pub const HIDE_ATTRIBUTION_HIGHLIGHTS: &str = "Hide Attribution Highlights";
/// A writing thread without a title, as the reference's popover names it.
pub const UNTITLED_THREAD: &str = "Untitled thread";
/// The person, who wrote the line from the file editor.
pub const YOU: &str = "You";
/// The attribution could not be loaded.
pub const ATTRIBUTION_UNAVAILABLE: &str = "Attribution unavailable";

/// How long the pointer rests on a line before the popover shows, as the reference's.
pub const HOVER_DELAY: Duration = Duration::from_millis(500);

/// The editor's background highlight of the lines.
const ATTRIBUTION: HighlightKey = HighlightKey::HighlightsTreeView(209);

/// Who a color stands for: the person, or a thread whatever its turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Writer {
    Person,
    Thread(ThreadId),
}

impl Writer {
    const fn of(author: LineAuthor) -> Self {
        match author {
            LineAuthor::Person => Self::Person,
            LineAuthor::Thread { thread, .. } => Self::Thread(thread),
        }
    }
}

/// What a tab knows of who wrote its lines.
#[derive(Default)]
pub(super) struct Attribution {
    shown: bool,
    failed: bool,
    /// The writer of each line, as last read.
    lines: Vec<Option<LineWriter>>,
    /// The runs of lines painted, with the palette index of each; empty while hidden.
    painted: Vec<(Range<u32>, usize)>,
    /// The line under the pointer, and the popover once the pointer rested on it.
    hovered: Option<u32>,
    popover: Option<(u32, Point<Pixels>)>,
    hover: Option<Task<()>>,
    read: Option<Task<()>>,
    events: Option<Task<()>>,
}

impl FileTab {
    /// Whether someone in the Trama wrote a line of the file, which offers the highlights.
    pub fn attribution_available(&self) -> bool {
        !self.is_recorded() && self.attribution.lines.iter().any(Option::is_some)
    }

    pub const fn attribution_shown(&self) -> bool {
        self.attribution.shown
    }

    /// Whether the "…" menu offers the highlights and, then, whether they show.
    pub fn attribution_option(&self) -> Option<bool> {
        self.attribution_available()
            .then_some(self.attribution.shown)
    }

    /// The runs of lines painted, counted from zero, with the index of each one's color among the
    /// theme's player colors past the local player's.
    pub fn attribution_highlights(&self) -> Vec<(Range<u32>, usize)> {
        self.attribution.painted.clone()
    }

    /// Who wrote each line, as the popover names them; none for a line without author.
    pub fn attribution_writers(&self) -> Vec<Option<String>> {
        self.attribution
            .lines
            .iter()
            .map(|line| line.as_ref().map(writer_name))
            .collect()
    }

    /// What the popover shows once the pointer rests on a line with an author.
    pub fn attribution_popover(&self) -> Option<String> {
        let (line, _) = self.attribution_target()?;
        Some(writer_name(line))
    }

    /// The "…" menu's attribution highlights, and `pane::ToggleAttributionHighlights`.
    pub fn toggle_attribution_highlights(&mut self, cx: &mut Context<Self>) {
        if !self.attribution.shown && !self.attribution_available() {
            return;
        }
        self.attribution.shown = !self.attribution.shown;
        self.dismiss_attribution_popover();
        self.paint_attribution(cx);
        cx.notify();
    }

    /// Follows the instance's events: the tab reads its authors again when they change.
    pub(super) fn watch_attribution(&mut self, cx: &mut Context<Self>) {
        let (Some(files), Some(root)) = (self.revision_files(), self.file.root()) else {
            return;
        };
        let path = root.join(&self.file.path);
        let real = path.canonicalize().unwrap_or(path);
        let mut events = files.events();
        self.attribution.events = Some(cx.spawn(async move |this, cx| {
            loop {
                let changed = match events.recv().await {
                    Ok(InstanceEvent::LineAuthorsChanged { paths }) => paths.contains(&real),
                    Ok(InstanceEvent::ThreadDeleted { .. }) | Err(RecvError::Lagged(_)) => true,
                    Ok(_) => false,
                    Err(RecvError::Closed) => break,
                };
                if changed && this.update(cx, Self::refresh_attribution).is_err() {
                    break;
                }
            }
        }));
        self.refresh_attribution(cx);
    }

    /// Reads again who wrote the lines of the text the tab shows now.
    pub(super) fn refresh_attribution(&mut self, cx: &mut Context<Self>) {
        let (Some(files), Some(root)) = (self.revision_files(), self.file.root()) else {
            return;
        };
        let Content::Text {
            buffer,
            document: Some(_),
            ..
        } = &self.content
        else {
            return;
        };
        let snapshot = buffer.read(cx).snapshot();
        let read = files.line_authors(root.join(&self.file.path), snapshot.text());
        let path: PathBuf = self.file.path.clone();
        self.attribution.read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                this.attribution.failed = result.is_err();
                let lines = result.unwrap_or_else(|error| {
                    tracing::warn!(path = %path.display(), %error, "the line authors could not be read");
                    Vec::new()
                });
                if this.attribution.lines != lines {
                    this.dismiss_attribution_popover();
                }
                this.attribution.lines = lines;
                this.paint_attribution(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Colors the lines by who wrote them, or takes the colors off while hidden.
    fn paint_attribution(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let palette = cx.theme().players().0.len().saturating_sub(1).max(1);
        let runs = if self.attribution.shown {
            runs(&self.attribution.lines)
        } else {
            Vec::new()
        };
        let colors = assign_colors(&runs, palette);
        self.attribution.painted = runs
            .iter()
            .zip(&colors)
            .map(|((rows, _), color)| (rows.clone(), *color))
            .collect();
        editor.update(cx, |editor, cx| {
            editor.clear_background_highlights(ATTRIBUTION, cx);
            if runs.is_empty() {
                return;
            }
            let buffer = editor.buffer().read(cx).snapshot(cx);
            let max = buffer.max_point().row;
            let ranges: Vec<Range<Anchor>> = runs
                .iter()
                .filter(|(rows, _)| rows.start <= max)
                .map(|(rows, _)| {
                    let last = (rows.end - 1).min(max);
                    let end = buffer.clip_point(TextPoint::new(last, u32::MAX), Bias::Left);
                    buffer.anchor_before(TextPoint::new(rows.start, 0))..buffer.anchor_after(end)
                })
                .collect();
            editor.highlight_background(
                ATTRIBUTION,
                &ranges,
                move |index, theme| {
                    let players = &theme.players().0;
                    let color = colors.get(*index).copied().unwrap_or_default();
                    players
                        .get(color + 1)
                        .or_else(|| players.first())
                        .map_or_else(gpui::transparent_black, |player| player.selection)
                },
                cx,
            );
        });
    }

    /// The pointer moved over the file: a popover follows once it rests on an attributed line.
    pub(super) fn hover_attribution(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.attribution.shown {
            return;
        }
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let row = editor
            .update(cx, |editor, cx| row_at(editor, position, window, cx))
            .filter(|row| self.attributed_line(*row).is_some());
        if row == self.attribution.hovered {
            return;
        }
        self.dismiss_attribution_popover();
        self.attribution.hovered = row;
        let Some(row) = row else {
            cx.notify();
            return;
        };
        self.attribution.hover = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            this.update(cx, |this, cx| {
                if this.attribution.hovered == Some(row) {
                    this.attribution.popover = Some((row, position));
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// The pointer left the file.
    pub(super) fn leave_attribution(&mut self, cx: &mut Context<Self>) {
        if self.attribution.hovered.is_some() || self.attribution.popover.is_some() {
            self.dismiss_attribution_popover();
            cx.notify();
        }
    }

    fn dismiss_attribution_popover(&mut self) {
        self.attribution.hovered = None;
        self.attribution.popover = None;
        self.attribution.hover = None;
    }

    fn attributed_line(&self, row: u32) -> Option<&LineWriter> {
        self.attribution.lines.get(row as usize)?.as_ref()
    }

    fn attribution_target(&self) -> Option<(&LineWriter, Point<Pixels>)> {
        let (row, position) = self.attribution.popover?;
        Some((self.attributed_line(row)?, position))
    }

    /// The error is a file status, independent of where the pointer is.
    pub(super) fn render_attribution_error(&self) -> Option<impl IntoElement> {
        self.attribution.failed.then(|| {
            div().px_2().py_1().child(
                Label::new(ATTRIBUTION_UNAVAILABLE)
                    .size(LabelSize::Small)
                    .color(Color::Warning),
            )
        })
    }

    /// The popover of the line the pointer rests on: who wrote it and when.
    pub(super) fn render_attribution_popover(&self) -> Option<impl IntoElement> {
        let (line, position) = self.attribution_target()?;
        let age = crate::time_label::revision_age(line.at, Clock::now(&SystemClock));
        let body = v_flex()
            .gap_0p5()
            .child(
                Label::new(writer_name(line))
                    .size(LabelSize::Small)
                    .color(Color::Default),
            )
            .child(Label::new(age).size(LabelSize::XSmall).color(Color::Muted));
        Some(gpui::deferred(
            gpui::anchored()
                .position(position + gpui::point(px(0.), px(16.)))
                .child(
                    div()
                        .debug_selector(|| "file-attribution-popover".to_owned())
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(color(style::BORDER))
                        .bg(color(style::ELEMENT_BACKGROUND))
                        .shadow_md()
                        .child(body),
                ),
        ))
    }
}

/// How the popover names who wrote a line.
fn writer_name(line: &LineWriter) -> String {
    match line.author {
        LineAuthor::Person => YOU.to_owned(),
        LineAuthor::Thread { .. } => line
            .title
            .clone()
            .unwrap_or_else(|| UNTITLED_THREAD.to_owned()),
    }
}

/// The runs of consecutive lines with the same writer, by row.
fn runs(lines: &[Option<LineWriter>]) -> Vec<(Range<u32>, Writer)> {
    let mut runs: Vec<(Range<u32>, Writer)> = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        let (Some(line), Ok(row)) = (line, u32::try_from(row)) else {
            continue;
        };
        let writer = Writer::of(line.author);
        match runs.last_mut() {
            Some((rows, last)) if rows.end == row && *last == writer => rows.end += 1,
            _ => runs.push((row..row + 1, writer)),
        }
    }
    runs
}

/// The palette index of each run, as the reference's `AttributionColors::assign`: a writer keeps
/// its color; a new writer takes the next one in order, skipping the color of the runs right above
/// and below it.
fn assign_colors(runs: &[(Range<u32>, Writer)], palette: usize) -> Vec<usize> {
    let mut assigned: HashMap<Writer, usize> = HashMap::new();
    let mut colors: Vec<usize> = Vec::with_capacity(runs.len());
    for (index, (rows, writer)) in runs.iter().enumerate() {
        if let Some(known) = assigned.get(writer) {
            colors.push(*known);
            continue;
        }
        let above = index
            .checked_sub(1)
            .filter(|above| runs[*above].0.end == rows.start)
            .map(|above| colors[above]);
        let below = runs
            .get(index + 1)
            .filter(|(below, _)| below.start == rows.end)
            .and_then(|(_, next)| assigned.get(next).copied());
        let mut color = assigned.len() % palette;
        for _ in 0..palette {
            if Some(color) != above && Some(color) != below {
                break;
            }
            color = (color + 1) % palette;
        }
        assigned.insert(*writer, color);
        colors.push(color);
    }
    colors
}

/// The line of the file under the pointer, counted from zero.
fn row_at(
    editor: &mut Editor,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> Option<u32> {
    let bounds = *editor.last_bounds()?;
    if !bounds.contains(&position) {
        return None;
    }
    let snapshot = editor.snapshot(window, cx);
    let first = DisplayRow(whole_rows(editor.scroll_position(cx).y));
    let top = editor.display_to_pixel_point(DisplayPoint::new(first, 0), &snapshot, window, cx)?;
    let next = DisplayPoint::new(DisplayRow(first.0 + 1), 0);
    let below = editor.display_to_pixel_point(next, &snapshot, window, cx)?;
    let height = below.y - top.y;
    if height <= px(0.) {
        return None;
    }
    let offset = (position.y - bounds.top() - top.y) / height;
    let row = DisplayRow(first.0.saturating_add(whole_rows(f64::from(offset))));
    if row > snapshot.display_snapshot.max_point().row() {
        return None;
    }
    Some(
        DisplayPoint::new(row, 0)
            .to_point(&snapshot.display_snapshot)
            .row,
    )
}

/// The whole rows in a count of rows, none below zero.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to the range of `u32` first"
)]
fn whole_rows(rows: f64) -> u32 {
    rows.floor().clamp(0.0, f64::from(u32::MAX)) as u32
}

#[cfg(test)]
#[path = "file_tab_attribution_tests.rs"]
mod tests;
