//! The rail of the person's messages, at the right edge of the transcript (#137), as the
//! reference's `UserMessageRail`: a dash per message of the person, in order, the one of the
//! message at the top of the view brighter and longer, and the bookmarked ones in the accent color.
//!
//! Hovering a dash opens its card at the left of the rail (#171): the prompt, the summary of its
//! turn once the runtime has it, who sent it, the model and the provider, when it was sent, and the
//! keys of the rail. A click scrolls the transcript to the message, ⌘-click (Ctrl-click off macOS)
//! bookmarks it or removes its bookmark, and ⌥-scroll (Alt-scroll) over the transcript or the rail
//! jumps from message to message.

use editor::{Bias, MultiBufferOffset, ToPoint as _, display_map::DisplaySnapshot};
use gpui::{
    AnyElement, ClickEvent, Context, DispatchPhase, MouseButton, ScrollDelta, ScrollEvent, Window,
    canvas,
};
use trama_runtime::auth::AuthTarget;
use ui::Tooltip;
use ui::prelude::*;

use super::ThreadView;
use super::composer_bar::provider_icon;
use crate::style::{self, color};
use crate::thread_store::MessageDetails;

/// The colors of the reference's dashes: the current one, and the others.
const CURRENT: u32 = 0x0098_9a9d;
const MARKER: u32 = 0x004b_4e54;
/// The most dashes the rail shows, around the current one.
const MAX_MARKERS: usize = 24;
/// The width of the card, and how far above and below its dash it may reach.
const CARD_WIDTH: f32 = 300.;
const CARD_REACH: f32 = 400.;
/// How many pixels of a trackpad's scroll count as a line of ⌥-scroll.
const PIXELS_PER_LINE: f32 = 20.;

/// The keys of the rail, as the reference's hints write them.
const BOOKMARK_KEY: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl"
};
const MARKER_SCROLL_KEY: &str = if cfg!(target_os = "macos") {
    "⌥"
} else {
    "Alt"
};

/// The rail's state: the dash under the mouse, whose card shows (#171), the ⌥-scroll not yet
/// spent on a jump, in lines, and the last jump's marker and actual scroll top, when the last
/// message is still visible.
#[derive(Default)]
pub(super) struct RailState {
    pub(super) hover: Option<usize>,
    pub(super) marker_scroll: f32,
    pub(super) jump: Option<(usize, f64)>,
}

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

    /// Names the person who sends the thread's messages, on the card of the rail.
    pub fn set_person(&mut self, person: impl Into<SharedString>) {
        self.person = person.into();
    }

    /// Opens the card of the dash, as the mouse on it does, or closes it.
    pub fn hover_rail_marker(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.rail.hover = index;
        cx.notify();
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
            if let Some((index, jump_top)) = self.rail.jump
                && index < messages.len()
                && (top - jump_top).abs() <= 0.5
            {
                return index;
            }
            let bottom = editor
                .visible_line_count()
                .map_or(top, |visible| top + visible - 1.0);
            let snapshot = editor.display_snapshot(cx);
            let end = f64::from(snapshot.max_point().row().0);
            let line = if bottom >= end { bottom } else { top };
            messages
                .partition_point(|message| message_row(&snapshot, message.start) <= line + 0.5)
                .saturating_sub(1)
        }))
    }

    /// Scrolls the transcript so the message starts at the top.
    pub fn jump_to_message(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self
            .document
            .person
            .get(index)
            .filter(|_| self.editing.is_none())
        else {
            return;
        };
        let top = self.editor.update(cx, |editor, cx| {
            let mut position = editor.scroll_position(cx);
            position.y = message_row(&editor.display_snapshot(cx), message.start);
            editor.set_scroll_position(position, window, cx);
            editor.scroll_position(cx).y
        });
        self.rail.jump = Some((index, top));
        cx.notify();
    }

    /// Jumps a message up or down for each line the ⌥-scroll moved, as the reference's "scroll
    /// by marker".
    fn scroll_by_marker(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / PIXELS_PER_LINE,
        };
        self.rail.marker_scroll += lines;
        let steps = self.rail.marker_scroll.trunc();
        if steps == 0. {
            return;
        }
        self.rail.marker_scroll -= steps;
        let Some(current) = self.rail_current(cx) else {
            return;
        };
        let last = self.document.person.len().saturating_sub(1);
        // A scroll down, a negative delta, moves to the later messages.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let moved = steps.abs() as usize;
        let target = if steps < 0. {
            current.saturating_add(moved).min(last)
        } else {
            current.saturating_sub(moved)
        };
        self.jump_to_message(target, window, cx);
    }

    /// The transcript, with the rail at its right edge and ⌥-scroll over both.
    pub(super) fn render_transcript_with_rail(&self, cx: &mut Context<Self>) -> Div {
        let rail = self.render_rail(cx);
        self.render_transcript(cx)
            .child(Self::marker_scroll(cx))
            .children(rail)
    }

    /// Takes an ⌥-scroll over the transcript and the rail before the editor scrolls with it.
    fn marker_scroll(cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !bounds.contains(&event.position) {
                        return;
                    }
                    let handled = view.update(cx, |this, cx| {
                        if event.modifiers.alt
                            && this.editing.is_none()
                            && !this.document.person.is_empty()
                        {
                            this.scroll_by_marker(event, window, cx);
                            return true;
                        }
                        this.rail.marker_scroll = 0.;
                        if this.rail.jump.take().is_some() {
                            cx.notify();
                        }
                        false
                    });
                    if matches!(handled, Ok(true)) {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The rail, when the thread has a message of the person.
    pub(super) fn render_rail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.rail_current(cx)?;
        let messages = &self.document.person;
        let first = current
            .saturating_sub(MAX_MARKERS / 2)
            .min(messages.len().saturating_sub(MAX_MARKERS));
        let end = (first + MAX_MARKERS).min(messages.len());
        let markers: Vec<_> = (first..end)
            .map(|index| self.render_marker(index, index == current, cx))
            .collect();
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

    /// The dash of the message, with its card while the mouse is on it.
    fn render_marker(&self, index: usize, is_current: bool, cx: &Context<Self>) -> AnyElement {
        let start = self.document.person[index].start;
        let message = self.document.message_at(start);
        let details = message.and_then(|message| self.store.read(cx).message_details(message));
        let bookmarked = details.as_ref().is_some_and(|details| details.bookmarked);
        let selector = format!(
            "rail-marker-{index}{}{}",
            if is_current { "-current" } else { "" },
            if bookmarked { "-bookmarked" } else { "" }
        );
        let dash_color = match (bookmarked, is_current) {
            (true, _) => style::ACCENT,
            (false, true) => CURRENT,
            (false, false) => MARKER,
        };
        let dash = div()
            .debug_selector(move || selector)
            .h(px(2.))
            .w(px(if is_current { 16. } else { 10. }))
            .rounded_sm()
            .bg(color(dash_color));
        let card = (self.rail.hover == Some(index))
            .then(|| self.render_rail_card(index, details, &self.person));
        h_flex()
            .id(("user-message-marker", index))
            .relative()
            .justify_end()
            .w(px(20.))
            .py(px(3.))
            .cursor_pointer()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.rail.hover = Some(index);
                } else if this.rail.hover == Some(index) {
                    this.rail.hover = None;
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.modifiers().secondary(cx) {
                    if let Some(message) = message {
                        this.store.update(cx, |store, cx| {
                            store.toggle_message_bookmark(message, cx);
                        });
                    }
                } else {
                    this.jump_to_message(index, window, cx);
                }
            }))
            .child(dash)
            .children(card)
            .into_any_element()
    }

    /// The card of a dash, left of the rail and centered on the dash, as the reference's.
    fn render_rail_card(
        &self,
        index: usize,
        details: Option<MessageDetails<'_>>,
        person: &SharedString,
    ) -> AnyElement {
        let prompt = self.rail_prompt(index);
        let bookmarked = details.as_ref().is_some_and(|details| details.bookmarked);
        let action = if bookmarked { "remove" } else { "bookmark" };
        let prompt_selector = format!("rail-card-prompt-{prompt}");
        let sender_selector = format!("rail-card-sender-{person}");
        let mut card = v_flex()
            .debug_selector(|| "rail-card".to_owned())
            .occlude()
            .w(px(CARD_WIDTH))
            .p_2()
            .gap_1p5()
            .rounded_lg()
            .border_1()
            .border_color(color(style::BORDER))
            .bg(color(style::ELEMENT_BACKGROUND))
            .shadow_md()
            .text_size(px(13.))
            .line_height(px(18.))
            .child(
                div()
                    .debug_selector(move || prompt_selector)
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_color(color(style::TEXT))
                    .child(prompt),
            );
        if let Some(summary) = details.as_ref().and_then(|details| details.summary) {
            let selector = format!("rail-card-summary-{summary}");
            card = card.child(card_divider()).child(
                div()
                    .debug_selector(|| "rail-card-summary".to_owned())
                    .text_color(color(style::TEXT_MUTED))
                    .child(
                        div()
                            .debug_selector(move || selector)
                            .child(summary.to_owned()),
                    ),
            );
        }
        card = card.child(card_divider()).child(
            card_row(sender_selector)
                .child(crate::account::initials_avatar(person, "rail-card-avatar"))
                .child(Label::new(person.clone()).size(LabelSize::Small).truncate()),
        );
        if let Some(details) = details {
            card = card.child(model_row(&details)).child(
                card_row("rail-card-time".to_owned())
                    .child(card_icon(IconName::Clock))
                    .child(
                        Label::new(crate::time_label::sent_label(
                            details.sent_at,
                            &jiff::Zoned::now(),
                        ))
                        .size(LabelSize::Small),
                    ),
            );
        }
        let card = card
            .child(card_divider())
            .child(card_hint(
                format!("{BOOKMARK_KEY} + click to {action}"),
                None,
            ))
            .child(card_hint(
                format!("{MARKER_SCROLL_KEY} + scroll by marker"),
                Some("rail-card-scroll-hint"),
            ));
        div()
            .absolute()
            .right(px(24.))
            .top(px(-CARD_REACH))
            .h(px(2. * CARD_REACH))
            .flex()
            .flex_col()
            .justify_center()
            .child(card)
            .into_any_element()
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

    /// The message, its lines joined with spaces, for the card to cut at two lines.
    fn rail_prompt(&self, index: usize) -> String {
        let range = &self.document.person[index];
        let text = self.document.text.get(range.clone()).unwrap_or_default();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// The line between the parts of the card.
fn card_divider() -> impl IntoElement {
    div().h(px(1.)).w_full().bg(color(style::BORDER))
}

/// A line of the card with its icon.
fn card_row(selector: String) -> Div {
    h_flex()
        .debug_selector(move || selector)
        .gap_1p5()
        .min_w_0()
}

fn card_icon(icon: IconName) -> Icon {
    Icon::new(icon).size(IconSize::XSmall).color(Color::Muted)
}

/// The model of the message's turn, and its provider in gray, cut with "…".
fn model_row(details: &MessageDetails<'_>) -> impl IntoElement {
    let model = details.model;
    let provider = match AuthTarget::parse(&model.provider_id) {
        Some(AuthTarget::Provider(provider)) => provider.to_string(),
        Some(AuthTarget::ClaudeAgent) => "Claude Agent".to_owned(),
        _ => model.provider_id.clone(),
    };
    let selector = format!("rail-card-model-{}-via-{provider}", model.model_id);
    card_row(selector)
        .child(card_icon(provider_icon(Some(&model.provider_id))))
        .child(
            Label::new(model.model_id.clone())
                .size(LabelSize::Small)
                .truncate(),
        )
        .child(
            Label::new(format!("via {provider}"))
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate(),
        )
}

fn card_hint(text: String, selector: Option<&'static str>) -> impl IntoElement {
    let selector = selector.map_or_else(|| format!("rail-card-hint-{text}"), str::to_owned);
    div()
        .debug_selector(move || selector)
        .text_size(px(12.))
        .text_color(color(style::TEXT_TERTIARY))
        .child(text)
}

pub(super) fn message_row(snapshot: &DisplaySnapshot, start: usize) -> f64 {
    let point = MultiBufferOffset(start).to_point(snapshot.buffer_snapshot());
    f64::from(snapshot.point_to_display_point(point, Bias::Left).row().0)
}
