//! The rail of the person's messages, at the right edge of the transcript (#137), as the
//! reference's `UserMessageRail`: a dash per message of the person, in order, the one of the
//! message at the top of the view brighter and longer. Hovering a dash shows the start of its
//! message, and a click scrolls the transcript to it.

use editor::{Bias, Editor, MultiBufferOffset, ToPoint as _};
use gpui::{Context, MouseButton, Window};
use ui::Tooltip;
use ui::prelude::*;

use super::ThreadView;
use crate::style::color;

/// The rows of the avatar above the first line of a message.
const AVATAR_ROWS: f64 = 2.0;
/// The colors of the reference's dashes: the current one, and the others.
const CURRENT: u32 = 0x0098_9a9d;
const MARKER: u32 = 0x004b_4e54;
/// The most dashes the rail shows, around the current one.
const MAX_MARKERS: usize = 24;
/// The longest start of a message the tooltip of a dash shows.
const TOOLTIP_CHARS: usize = 80;

impl ThreadView {
    /// Where each message of the person starts in the transcript, in order. While an earlier
    /// prompt is edited the transcript is split, and the rail shows nothing.
    pub fn rail_messages(&self) -> Vec<usize> {
        if self.editing.is_some() {
            return Vec::new();
        }
        self.document
            .person
            .iter()
            .map(|message| message.start)
            .collect()
    }

    /// The message at the top of the view: the last one that starts there or above it, or the
    /// first when the view is above all of them. Once the view reaches the end of the transcript,
    /// it is the last message the view shows.
    pub fn rail_current(&self, cx: &mut Context<Self>) -> Option<usize> {
        let starts = self.rail_messages();
        if starts.is_empty() {
            return None;
        }
        let rows = self.rail_rows(&starts, cx);
        let (top, bottom, end) = self.editor.update(cx, |editor, cx| {
            let top = editor.scroll_position(cx).y;
            let end = f64::from(editor.display_snapshot(cx).max_point().row().0);
            let bottom = editor
                .visible_line_count()
                .map_or(top, |visible| top + visible - 1.0);
            (top, bottom, end)
        });
        let line = if bottom >= end {
            bottom
        } else {
            top + AVATAR_ROWS
        };
        Some(rows.iter().rposition(|row| *row <= line + 0.5).unwrap_or(0))
    }

    /// Scrolls the transcript so the message starts at the top, its avatar above it.
    pub fn jump_to_message(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let starts = self.rail_messages();
        let Some(&row) = self.rail_rows(&starts, cx).get(index) else {
            return;
        };
        self.editor.update(cx, |editor, cx| {
            let mut position = editor.scroll_position(cx);
            position.y = (row - AVATAR_ROWS).max(0.0);
            editor.set_scroll_position(position, window, cx);
        });
        cx.notify();
    }

    /// The display row of each start.
    fn rail_rows(&self, starts: &[usize], cx: &mut Context<Self>) -> Vec<f64> {
        self.editor.update(cx, |editor: &mut Editor, cx| {
            let snapshot = editor.display_snapshot(cx);
            starts
                .iter()
                .map(|&start| {
                    let point = MultiBufferOffset(start).to_point(snapshot.buffer_snapshot());
                    f64::from(snapshot.point_to_display_point(point, Bias::Left).row().0)
                })
                .collect()
        })
    }

    /// The transcript, with the rail at its right edge.
    pub(super) fn render_transcript_with_rail(&self, cx: &mut Context<Self>) -> Div {
        let rail = self.render_rail(cx);
        self.render_transcript(cx).children(rail)
    }

    /// The rail, when the thread has a message of the person.
    pub(super) fn render_rail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.rail_current(cx)?;
        let starts = self.rail_messages();
        let first = current
            .saturating_sub(MAX_MARKERS / 2)
            .min(starts.len().saturating_sub(MAX_MARKERS));
        let shown = first..(first + MAX_MARKERS).min(starts.len());
        let markers = shown.map(|index| {
            let is_current = index == current;
            let summary = self.rail_summary(starts[index]);
            let dash = div()
                .debug_selector(move || {
                    if is_current {
                        format!("rail-marker-{index}-current")
                    } else {
                        format!("rail-marker-{index}")
                    }
                })
                .h(px(2.))
                .w(px(if is_current { 16. } else { 10. }))
                .rounded_sm()
                .bg(color(if is_current { CURRENT } else { MARKER }));
            h_flex()
                .id(("user-message-marker", index))
                .justify_end()
                .w(px(20.))
                .py(px(3.))
                .cursor_pointer()
                .tooltip(Tooltip::text(summary))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.jump_to_message(index, window, cx);
                }))
                .child(dash)
        });
        Some(
            v_flex()
                .id("user-message-rail")
                .debug_selector(|| "user-message-rail".to_owned())
                .absolute()
                .top_0()
                .bottom_0()
                .right_2()
                .justify_center()
                .children(markers)
                .into_any_element(),
        )
    }

    /// The start of the message, in a line.
    fn rail_summary(&self, start: usize) -> String {
        let text = self.document.text.get(start..).unwrap_or_default();
        let line = text.lines().next().unwrap_or_default().trim();
        if line.chars().count() > TOOLTIP_CHARS {
            let cut: String = line.chars().take(TOOLTIP_CHARS).collect();
            format!("{cut}…")
        } else {
            line.to_owned()
        }
    }
}
