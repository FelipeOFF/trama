//! The rail of the person's messages, at the right edge of the transcript (#137), as the
//! reference's `UserMessageRail`: a dash per message of the person, in order, the one of the
//! message at the top of the view brighter and longer. Hovering a dash shows the start of its
//! message, and a click scrolls the transcript to it.

use editor::{Bias, MultiBufferOffset, ToPoint as _, display_map::DisplaySnapshot};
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
    fn rail_current(&self, cx: &mut Context<Self>) -> Option<usize> {
        let messages = &self.document.person;
        if self.editing.is_some() || messages.is_empty() {
            return None;
        }
        Some(self.editor.update(cx, |editor, cx| {
            let top = editor.scroll_position(cx).y;
            let bottom = editor
                .visible_line_count()
                .map_or(top, |visible| top + visible - 1.0);
            let snapshot = editor.display_snapshot(cx);
            let end = f64::from(snapshot.max_point().row().0);
            let line = if bottom >= end {
                bottom
            } else {
                top + AVATAR_ROWS
            };
            messages
                .partition_point(|message| message_row(&snapshot, message.start) <= line + 0.5)
                .saturating_sub(1)
        }))
    }

    /// Scrolls the transcript so the message starts at the top, its avatar above it.
    pub fn jump_to_message(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self
            .document
            .person
            .get(index)
            .filter(|_| self.editing.is_none())
        else {
            return;
        };
        self.editor.update(cx, |editor, cx| {
            let mut position = editor.scroll_position(cx);
            let row = message_row(&editor.display_snapshot(cx), message.start);
            position.y = (row - AVATAR_ROWS).max(0.0);
            editor.set_scroll_position(position, window, cx);
        });
        cx.notify();
    }

    /// The transcript, with the rail at its right edge.
    pub(super) fn render_transcript_with_rail(&self, cx: &mut Context<Self>) -> Div {
        let rail = self.render_rail(cx);
        self.render_transcript(cx).children(rail)
    }

    /// The rail, when the thread has a message of the person.
    pub(super) fn render_rail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.rail_current(cx)?;
        let messages = &self.document.person;
        let first = current
            .saturating_sub(MAX_MARKERS / 2)
            .min(messages.len().saturating_sub(MAX_MARKERS));
        let end = (first + MAX_MARKERS).min(messages.len());
        let markers = (first..end).map(|index| {
            let is_current = index == current;
            let summary = self.rail_summary(messages[index].start);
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
                .when(first > 0, |rail| {
                    rail.child(Self::rail_overflow("Earlier", first - 1, cx))
                })
                .children(markers)
                .when(end < messages.len(), |rail| {
                    rail.child(Self::rail_overflow("Later", end, cx))
                })
                .into_any_element(),
        )
    }

    fn rail_overflow(label: &'static str, index: usize, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .id(("rail-overflow", index))
            .debug_selector(move || format!("rail-{label}"))
            .justify_end()
            .w_full()
            .py(px(3.))
            .cursor_pointer()
            .tooltip(Tooltip::text(label))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.jump_to_message(index, window, cx);
            }))
            .child("…")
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

fn message_row(snapshot: &DisplaySnapshot, start: usize) -> f64 {
    let point = MultiBufferOffset(start).to_point(snapshot.buffer_snapshot());
    f64::from(snapshot.point_to_display_point(point, Bias::Left).row().0)
}
