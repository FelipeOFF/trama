//! Comments on the transcript (#177), as in the reference: with an excerpt of the transcript
//! selected, typing opens a comment on it, as "Comment on Selection" and ⌥⌘M do.
//!
//! While the person writes, the excerpt is underlined on the accent's tint and a card under it
//! holds the comment, with the person's avatar, and the edit and "Turn Into Note" icons at its
//! right. The send keys send the comment as a message of its own, "Send Comment to Fork" sends it
//! to a new fork and ⎋ cancels it; the draft's message, sent meanwhile, takes the comment along.
//! Once delivered, the card stays under the excerpt with the comment's chain, the agent's
//! `<comment-reply>` answers included.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use editor::{Editor, EditorEvent, display_map::BlockContext};
use gpui::{
    Entity, Focusable as _, HighlightStyle, KeyContext, Stateful, Subscription, UnderlineStyle,
    WeakEntity,
};
use trama_core::comment::surrounding;
use trama_core::{CommentEntry, CommentGroup, CommentId, CommentThread, Comments};
use trama_runtime::NewHighlight;
use ui::Tooltip;
use ui::prelude::*;

use super::{AVATAR_SIZE, ThreadView};
use crate::style::{self, color};
use crate::{CancelComment, SendComment, SendCommentToSubthread, TurnCommentIntoNote};

/// The key context of the comment being written, and the one that says which keys send it.
pub const COMMENT_CONTEXT: &str = "TranscriptComment";
pub const COMMENT_SENDS_WITH_MODIFIER: &str = "CommentSendsWithModifier";
pub const COMMENT_SENDS_WITH_ENTER: &str = "CommentSendsWithEnter";
/// What the empty comment shows.
pub const COMMENT_PLACEHOLDER: &str = "Add a comment";
/// The tooltips of the card's icons: the reference's "Turn Into Note" and its description.
pub const TURN_INTO_NOTE: &str = "Turn Into Note";
pub const TURN_INTO_NOTE_DESCRIPTION: &str =
    "Highlights the text and keeps this as a note, not submitted to the agent.";
pub const EDIT_COMMENT: &str = "Edit Comment";

/// How many characters of a comment fit a line of the card, to size it.
const CARD_LINE_CHARS: usize = 72;

pub fn comment_text_rows(text: &str) -> usize {
    text.lines()
        .map(|line| line.chars().count().div_ceil(CARD_LINE_CHARS).max(1))
        .sum::<usize>()
        .max(1)
}

/// The comment the person writes on an excerpt of the transcript.
pub(super) struct PendingComment {
    /// The excerpt and the chain the comment continues; the comment itself is the editor's text.
    group: CommentGroup,
    editor: Entity<Editor>,
    /// The card's rows the blocks were laid out with.
    rows: u32,
    _subscription: Subscription,
}

/// A card under an excerpt: the comment being written, or a delivered one with its chain.
#[derive(Clone)]
pub(super) struct CommentCard {
    pub(super) id: String,
    pub(super) chain: Vec<CommentEntry>,
    pub(super) editor: Option<Entity<Editor>>,
    hidden: bool,
    pub(super) view: WeakEntity<ThreadView>,
}

impl CommentCard {
    pub(super) fn rows(&self, cx: &App) -> u32 {
        if self.hidden {
            return 1;
        }
        let chain: usize = self
            .chain
            .iter()
            .map(|entry| comment_text_rows(&entry.text))
            .sum();
        let typed = self
            .editor
            .as_ref()
            .map_or(0, |editor| comment_text_rows(&editor.read(cx).text(cx)));
        u32::try_from(chain + typed + 1).unwrap_or(u32::MAX)
    }
}

/// The comment threads the store delivered last, with the ones the person hid and the one she
/// viewed last.
#[derive(Default)]
pub(super) struct DeliveredComments {
    pub(super) threads: Arc<[CommentThread]>,
    pub(super) hidden: HashSet<String>,
    pub(super) last_viewed: Option<String>,
}

impl DeliveredComments {
    /// Keeps the threads the store delivers; whether they changed since the last delivery.
    pub(super) fn deliver(&mut self, threads: &Arc<[CommentThread]>) -> bool {
        if Arc::ptr_eq(&self.threads, threads) {
            return false;
        }
        self.threads = Arc::clone(threads);
        true
    }
}

impl ThreadView {
    /// Whether the person writes a comment on the transcript.
    pub const fn composing_comment(&self) -> bool {
        self.pending_comment.is_some()
    }

    /// The text of the comment being written.
    pub fn comment_text(&self, cx: &App) -> Option<String> {
        self.pending_comment
            .as_ref()
            .map(|pending| pending.editor.read(cx).text(cx))
    }

    /// The excerpt the comment being written is about.
    pub fn comment_quote(&self) -> Option<&str> {
        self.pending_comment
            .as_ref()
            .map(|pending| pending.group.quote.as_str())
    }

    /// "Comment on Selection" (⌥⌘M): opens a comment on the selected excerpt.
    pub fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_comment.is_some() {
            self.edit_comment(window, cx);
            return;
        }
        let selected = self.selected_range(cx);
        if selected.is_empty()
            && let Some(thread) = self.comment_at(selected.start)
        {
            self.reply_to_comment(&card_id(thread), window, cx);
            return;
        }
        self.open_comment(selected, "", Vec::new(), window, cx);
    }

    /// Opens a comment on the excerpt at `selected` with `text` typed, continuing `chain`; a
    /// selection that is not an excerpt of a recorded message opens none.
    fn open_comment(
        &mut self,
        selected: Range<usize>,
        text: &str,
        chain: Vec<CommentEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(group) = self.comment_group(selected, chain) else {
            return false;
        };
        self.start_comment(group, text, window, cx);
        true
    }

    fn start_comment(
        &mut self,
        group: CommentGroup,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.thread_menu = None;
        let editor = cx.new(|cx| {
            let mut editor = Editor::auto_height(1, 12, window, cx);
            editor.set_placeholder_text(COMMENT_PLACEHOLDER, window, cx);
            editor
        });
        if !text.is_empty() {
            editor.update(cx, |editor, cx| editor.insert(text, window, cx));
        }
        let subscription = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            if matches!(event, EditorEvent::Edited { .. }) {
                this.resize_comment(window, cx);
                this.keep_comment_draft(cx);
            }
        });
        window.focus(&editor.focus_handle(cx), cx);
        self.pending_comment = Some(PendingComment {
            group,
            editor,
            rows: 0,
            _subscription: subscription,
        });
        if !text.is_empty() {
            self.keep_comment_draft(cx);
        }
        self.refresh_comments(window, cx);
    }

    /// Keeps the comment being written with the thread, so it comes back when the thread opens
    /// again (L87); a blank one is none.
    fn keep_comment_draft(&self, cx: &mut Context<Self>) {
        let draft = self.pending_comment.as_ref().and_then(|pending| {
            let text = pending.editor.read(cx).text(cx);
            (!text.trim().is_empty()).then(|| {
                let mut group = pending.group.clone();
                group
                    .comments
                    .push(CommentEntry::new(self.person.to_string(), text));
                group
            })
        });
        self.store
            .update(cx, |store, _| store.keep_comment_draft(draft));
    }

    /// The comment's group for the excerpt at `selected`, with its context in the message.
    fn comment_group(
        &self,
        selected: Range<usize>,
        chain: Vec<CommentEntry>,
    ) -> Option<CommentGroup> {
        let excerpt = self.highlight_of(selected.clone())?;
        let text = &self.document.text;
        let start =
            selected.start + (text[selected.clone()].len() - text[selected].trim_start().len());
        let quote = start..start + excerpt.excerpt.len();
        let message = self.document.message_content_at(quote.start)?;
        let in_message = quote.start - message.start..quote.end - message.start;
        let (before, after) = surrounding(&text[message], in_message);
        Some(CommentGroup {
            id: Some(CommentId::new()),
            message: excerpt.message,
            offset: excerpt.offset,
            before,
            quote: excerpt.excerpt,
            after,
            comments: chain,
        })
    }

    /// Opens a comment on the selection when the person types on it, with what she typed; whether
    /// it opened one.
    pub(super) fn comment_by_typing(
        &mut self,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.editing.is_some() || self.pending_comment.is_some() {
            return false;
        }
        let selected = self.selected_range(cx);
        if selected.is_empty() || selected.end > self.document.text.len() {
            return false;
        }
        self.open_comment(selected, typed, Vec::new(), window, cx)
    }

    /// The edit icon of a delivered comment: a new comment that continues its chain.
    fn reply_to_comment(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_comment.is_some() || self.editing.is_some() {
            return;
        }
        let Some(delivered) = self
            .delivered_comments
            .threads
            .iter()
            .find(|thread| card_id(thread) == id)
        else {
            return;
        };
        let group = CommentGroup {
            comments: delivered.chain(),
            ..delivered.group.clone()
        };
        self.start_comment(group, "", window, cx);
    }

    pub(super) fn on_view_comment(
        &mut self,
        _: &super::ViewComment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.view_comment(window, cx) && !self.open_subagent_at_caret(cx) {
            cx.propagate();
        }
    }

    fn view_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing.is_some() {
            return false;
        }
        let threads = self.delivered_comments.threads.clone();
        let caret = self.selected_range(cx).start;
        if let Some(summary) = self.document.blocks.iter().find(|placed| {
            matches!(placed.block, super::Block::Comments { .. }) && placed.line.contains(&caret)
        }) && let Some(thread) = self.comment_at_summary(summary, &threads)
        {
            let group = &thread.group;
            let range = self.locate_group(group).or_else(|| {
                self.expand_excerpt(group.message, &group.quote, group.offset, window, cx)
            });
            if let Some(range) = range {
                if self.delivered_comments.hidden.remove(&card_id(thread)) {
                    self.refresh_comments(window, cx);
                }
                self.select_transcript(range, window, cx);
                return true;
            }
        }
        let Some(thread) = self.comment_at(caret) else {
            return false;
        };
        let key = summary_key(thread);
        let Some((_, open)) = self.comment_summary(&key) else {
            return false;
        };
        self.delivered_comments.last_viewed = Some(card_id(thread));
        if !open {
            self.toggle_fold(&key, window, cx);
        }
        if let Some((range, _)) = self.comment_summary(&key) {
            self.select_transcript(range, window, cx);
        }
        true
    }

    fn comment_at(&self, caret: usize) -> Option<&CommentThread> {
        self.delivered_comments.threads.iter().rev().find(|thread| {
            self.locate_group(&thread.group)
                .is_some_and(|range| range.contains(&caret))
        })
    }

    fn comment_summary(&self, key: &str) -> Option<(Range<usize>, bool)> {
        self.document
            .blocks
            .iter()
            .find_map(|placed| match &placed.block {
                super::Block::Comments {
                    key: found, open, ..
                } if found == key => Some((placed.line.clone(), *open)),
                _ => None,
            })
    }

    fn comment_at_summary<'a>(
        &self,
        summary: &crate::transcript::Placed,
        threads: &'a [CommentThread],
    ) -> Option<&'a CommentThread> {
        let super::Block::Comments { key, .. } = &summary.block else {
            return None;
        };
        let mut matches = threads.iter().filter(|thread| summary_key(thread) == *key);
        let first = matches.next()?;
        let Some(last) = &self.delivered_comments.last_viewed else {
            return Some(first);
        };
        std::iter::once(first)
            .chain(matches)
            .find(|thread| card_id(thread) == *last)
            .or(Some(first))
    }

    /// The edit icon of the comment being written: back to its text.
    pub fn edit_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = &self.pending_comment {
            window.focus(&pending.editor.focus_handle(cx), cx);
        }
    }

    /// Replaces the comment's text, as if the person typed it.
    pub fn set_comment_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = &self.pending_comment {
            pending
                .editor
                .update(cx, |editor, cx| editor.set_text(text, window, cx));
        }
    }

    /// ⎋ in the comment: drops it.
    pub fn cancel_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_comment.take().is_some() {
            self.keep_comment_draft(cx);
            window.focus(&self.editor.focus_handle(cx), cx);
            self.refresh_comments(window, cx);
        }
        self.restore_rejected_comment(window, cx);
    }

    pub(super) fn restore_rejected_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_comment.is_some() || self.editing.is_some() {
            return;
        }
        let mut recovered = Vec::new();
        while let Some(mut group) = self
            .store
            .update(cx, |store, _| store.take_rejected_comment())
        {
            let Some(entry) = group.comments.pop() else {
                continue;
            };
            if self.locate_group(&group).is_some() {
                self.start_comment(group, &entry.text, window, cx);
                break;
            }
            recovered.push(format!(
                "> {}\n\n{}",
                group.quote.replace('\n', "\n> "),
                entry.text
            ));
        }
        if !recovered.is_empty() {
            // The comment goes to the draft, so the thread keeps it no more as a comment.
            self.keep_comment_draft(cx);
            recovered.push(self.draft_text(cx));
            self.set_draft(&recovered.join("\n\n"), window, cx);
        }
    }

    /// The comment's group as it goes, the comment written last; none while it is blank.
    pub(super) fn take_comment(&mut self, cx: &mut Context<Self>) -> Option<CommentGroup> {
        let pending = self.pending_comment.as_ref()?;
        let text = pending.editor.read(cx).text(cx).trim().to_owned();
        if text.is_empty() {
            return None;
        }
        self.consume_comment(text, cx)
    }

    fn consume_comment(&mut self, text: String, cx: &mut Context<Self>) -> Option<CommentGroup> {
        let pending = self.pending_comment.take()?;
        let mut group = pending.group;
        group
            .comments
            .push(CommentEntry::new(self.person.to_string(), text));
        self.store
            .update(cx, |store, _| store.keep_comment_draft(Some(group.clone())));
        Some(group)
    }

    /// The send keys in the comment: send it as a message of its own.
    pub fn send_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.take_comment(cx) else {
            return;
        };
        self.store.update(cx, |store, cx| {
            store.send_comments(None, vec![group], false, cx);
        });
        window.focus(&self.editor.focus_handle(cx), cx);
        self.refresh_comments(window, cx);
    }

    /// "Send Comment to Fork": a new fork of the thread opens with the comment's chain.
    pub fn send_comment_to_fork(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.take_comment(cx) else {
            return;
        };
        self.store.update(cx, |store, cx| {
            store.send_comments_to_fork(None, vec![group], cx);
        });
        window.focus(&self.editor.focus_handle(cx), cx);
        self.refresh_comments(window, cx);
    }

    /// "Turn Into Note": highlights the excerpt with the comment as its note, which the agent
    /// does not get.
    pub fn turn_comment_into_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = &self.pending_comment else {
            return;
        };
        let note = pending.editor.read(cx).text(cx);
        let Some(group) = self.consume_comment(note.clone(), cx) else {
            return;
        };
        let highlight = NewHighlight {
            message: group.message,
            excerpt: group.quote.clone(),
            offset: group.offset,
            note: Some(note),
        };
        self.store
            .update(cx, |store, cx| store.add_comment_note(highlight, group, cx));
        window.focus(&self.editor.focus_handle(cx), cx);
        self.refresh_comments(window, cx);
    }

    /// Lays the cards out again when the comment being written takes more or fewer rows.
    fn resize_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.pending_card(cx) else {
            return;
        };
        let rows = card.rows(cx);
        if let Some(pending) = &mut self.pending_comment
            && pending.rows != rows
        {
            pending.rows = rows;
            self.refresh_comments(window, cx);
        }
        cx.notify();
    }

    fn refresh_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rendered.invalidate();
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        cx.notify();
    }

    fn pending_card(&self, cx: &Context<Self>) -> Option<CommentCard> {
        let pending = self.pending_comment.as_ref()?;
        Some(CommentCard {
            id: "pending".to_owned(),
            chain: pending.group.comments.clone(),
            editor: Some(pending.editor.clone()),
            hidden: false,
            view: cx.entity().downgrade(),
        })
    }

    /// Where each comment's excerpt shows in the transcript, with its card: the one being written
    /// and the delivered ones whose excerpt is in view.
    pub(super) fn comment_cards(&self, cx: &Context<Self>) -> Vec<(Range<usize>, CommentCard)> {
        if self.editing.is_some() {
            return Vec::new();
        }
        let view = cx.entity().downgrade();
        let threads = self.store.read(cx).comment_threads();
        let replying = self.pending_comment.as_ref().map(|pending| &pending.group);
        let mut cards: Vec<_> = threads
            .iter()
            .filter(|thread| replying.is_none_or(|group| !thread.group.same_chain(group)))
            .filter_map(|thread| {
                let range = self.locate_group(&thread.group)?;
                let id = card_id(thread);
                let hidden = self.delivered_comments.hidden.contains(&id);
                Some((
                    range,
                    CommentCard {
                        id,
                        chain: thread.chain(),
                        editor: None,
                        hidden,
                        view: view.clone(),
                    },
                ))
            })
            .collect();
        if let Some(card) = self.pending_card(cx)
            && let Some(range) = self
                .pending_comment
                .as_ref()
                .and_then(|pending| self.locate_group(&pending.group))
        {
            cards.push((range, card));
        }
        cards
    }

    fn locate_group(&self, group: &CommentGroup) -> Option<Range<usize>> {
        self.document
            .locate(group.message, &group.quote, group.offset)
    }

    /// The delivered comment chains of the thread, as the transcript's cards show them.
    pub fn comment_threads(&self, cx: &App) -> Vec<CommentThread> {
        self.store.read(cx).comment_threads().to_vec()
    }
}

fn card_id(thread: &CommentThread) -> String {
    thread.group.id.map_or_else(
        || format!("{}-{}", thread.group.message, thread.group.offset),
        |id| id.to_string(),
    )
}

fn summary_key(thread: &CommentThread) -> String {
    format!("comments-{}", thread.delivered_in)
}

/// The underline and tint of a commented excerpt, in the comments' accent.
pub(super) fn commented_style() -> HighlightStyle {
    HighlightStyle {
        background_color: Some(color(style::COMMENT_BACKGROUND)),
        underline: Some(UnderlineStyle {
            thickness: px(2.),
            color: Some(color(style::COMMENT_ACCENT)),
            wavy: false,
        }),
        ..HighlightStyle::default()
    }
}

/// A small avatar for a line of a card: the person's, or the agent's.
fn card_avatar(agent: bool) -> impl IntoElement {
    let size = AVATAR_SIZE - px(4.);
    div()
        .flex_none()
        .size(size)
        .rounded_full()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(if agent {
                IconName::Sparkle
            } else {
                IconName::Person
            })
            .size(IconSize::XSmall)
            .color(Color::Muted),
        )
}

fn card_entry(entry: &CommentEntry, selector: String) -> impl IntoElement {
    let agent = entry.from == trama_core::AGENT_AUTHOR;
    h_flex()
        .debug_selector(move || selector)
        .items_start()
        .gap_2()
        .child(card_avatar(agent))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(14.))
                .text_color(color(style::TEXT))
                .child(entry.text.clone()),
        )
}

/// The card's icons at its right: edit, and "Turn Into Note" on the comment being written.
fn card_icons(card: &CommentCard) -> impl IntoElement {
    let icon_button = |name: &'static str, icon: IconName, tooltip: &'static str| {
        let selector = format!("comment-{name}-{}", card.id);
        div().debug_selector(move || selector).child(
            IconButton::new(
                SharedString::from(format!("comment-{name}-{}", card.id)),
                icon,
            )
            .icon_size(IconSize::XSmall)
            .icon_color(Color::Muted)
            .tooltip(Tooltip::text(tooltip)),
        )
    };
    let pending = card.editor.is_some();
    let id = card.id.clone();
    let edit_view = card.view.clone();
    let edit = icon_button("edit", IconName::Pencil, EDIT_COMMENT).on_mouse_down(
        gpui::MouseButton::Left,
        move |_, window, cx| {
            cx.stop_propagation();
            edit_view
                .update(cx, |view, cx| {
                    if pending {
                        view.edit_comment(window, cx);
                    } else {
                        view.reply_to_comment(&id, window, cx);
                    }
                })
                .ok();
        },
    );
    let note_view = card.view.clone();
    let note = card.editor.is_some().then(|| {
        icon_button("note", IconName::Download, TURN_INTO_NOTE).on_mouse_down(
            gpui::MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                note_view
                    .update(cx, |view, cx| view.turn_comment_into_note(window, cx))
                    .ok();
            },
        )
    });
    h_flex()
        .flex_none()
        .gap_0p5()
        .child(edit)
        .children(note)
        .children((!pending).then(|| delivered_indicator(card)))
}

fn delivered_indicator(card: &CommentCard) -> impl IntoElement {
    let id = card.id.clone();
    let selector = format!("delivered-comment-indicator-{id}");
    let view = card.view.clone();
    let (icon, label) = if card.hidden {
        (IconName::ChevronRight, "Show Comment Thread")
    } else {
        (IconName::ChevronDown, "Hide Comment Thread")
    };
    div().debug_selector(move || selector).child(
        IconButton::new(SharedString::from(format!("delivered-comment-{id}")), icon)
            .icon_size(IconSize::XSmall)
            .icon_color(Color::Muted)
            .tooltip(Tooltip::text(label))
            .on_click(move |_, window, cx| {
                view.update(cx, |view, cx| {
                    if !view.delivered_comments.hidden.remove(&id) {
                        view.delivered_comments.hidden.insert(id.clone());
                    }
                    view.refresh_comments(window, cx);
                })
                .ok();
            }),
    )
}

/// The comment actions of the card's keys: send, send to a fork, cancel and "Turn Into Note".
fn with_comment_actions(card: Stateful<Div>, view: &WeakEntity<ThreadView>) -> Stateful<Div> {
    let on = |action: fn(&mut ThreadView, &mut Window, &mut Context<ThreadView>)| {
        let view = view.clone();
        move |window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| action(view, window, cx)).ok();
        }
    };
    let (send, fork, cancel, note) = (
        on(ThreadView::send_comment),
        on(ThreadView::send_comment_to_fork),
        on(ThreadView::cancel_comment),
        on(ThreadView::turn_comment_into_note),
    );
    card.on_action(move |_: &SendComment, window, cx| send(window, cx))
        .on_action(move |_: &SendCommentToSubthread, window, cx| fork(window, cx))
        .on_action(move |_: &CancelComment, window, cx| cancel(window, cx))
        .on_action(move |_: &TurnCommentIntoNote, window, cx| note(window, cx))
}

/// The card of a comment under its excerpt: the accent's bar at its left, each comment of the
/// chain with its avatar, the comment being written, and the edit and "Turn Into Note" icons.
pub(super) fn render_comment_card(card: &CommentCard, cx: &mut BlockContext) -> AnyElement {
    if card.hidden {
        return h_flex()
            .pl(cx.margins.gutter.full_width())
            .h(cx.line_height)
            .child(delivered_indicator(card))
            .into_any_element();
    }
    let sends_with_modifier = card
        .view
        .upgrade()
        .is_none_or(|view| view.read(cx.app).sends_with_modifier());
    let mut context = KeyContext::default();
    context.add(COMMENT_CONTEXT);
    context.add(if sends_with_modifier {
        COMMENT_SENDS_WITH_MODIFIER
    } else {
        COMMENT_SENDS_WITH_ENTER
    });
    let entries = card
        .chain
        .iter()
        .enumerate()
        .map(|(index, entry)| card_entry(entry, format!("comment-entry-{}-{index}", card.id)));
    let id = card.id.clone();
    let body = h_flex()
        .id(SharedString::from(format!("comment-card-{id}")))
        .debug_selector(move || format!("comment-card-{id}"))
        .key_context(context);
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py_0p5()
        .w_full()
        .child(
            with_comment_actions(body, &card.view)
                // A width of its own: the editor of a comment being written has none to give.
                .w(px(super::REQUEST_WIDTH))
                .items_start()
                .gap_2()
                .pl_2()
                .pr_1()
                .py_1()
                .rounded_r_md()
                .bg(color(style::ELEMENT_BACKGROUND))
                .border_l_2()
                .border_color(color(style::COMMENT_ACCENT))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .children(entries)
                        .when_some(card.editor.clone(), |this, editor| {
                            this.child(
                                h_flex()
                                    .items_start()
                                    .gap_2()
                                    .child(card_avatar(false))
                                    .child(
                                        div()
                                            .debug_selector(|| "comment-editor".to_owned())
                                            .flex_1()
                                            .min_w_0()
                                            .child(editor),
                                    ),
                            )
                        }),
                )
                .child(card_icons(card)),
        )
        .into_any_element()
}

/// The line of a message's comments (#177), "N comments" with its chevron, and when open, each
/// comment's excerpt cut to a line on the accent's tint and its comments under it.
pub(super) fn render_comments(
    key: &str,
    comments: &Comments,
    open: bool,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let view = view.clone();
    let toggle = key.to_owned();
    let selector = format!("comments-{key}");
    let line_height = cx.line_height;
    let groups = comments.groups.clone();
    v_flex()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .w_full()
        .child(
            h_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .h(line_height)
                .gap_1()
                .cursor_pointer()
                .child(Label::new(comments.label()).color(Color::Muted))
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
                )
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| view.toggle_fold(&toggle, window, cx))
                        .ok();
                }),
        )
        .when(open, |this| {
            this.child(
                v_flex()
                    .debug_selector({
                        let key = key.to_owned();
                        move || format!("comments-open-{key}")
                    })
                    .max_w(px(super::REQUEST_WIDTH))
                    .p_1()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .children(groups.into_iter().enumerate().map(|(index, group)| {
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .debug_selector(move || format!("comments-quote-{index}"))
                                    .px_1()
                                    .h(line_height)
                                    .flex()
                                    .items_center()
                                    .bg(color(style::COMMENT_BACKGROUND))
                                    .child(
                                        Label::new(group.quote.replace('\n', " "))
                                            .size(LabelSize::Small)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .ml_1()
                                    .pl_2()
                                    .py_0p5()
                                    .gap_1()
                                    .rounded_r_md()
                                    .bg(color(style::ELEMENT_BACKGROUND))
                                    .border_l_2()
                                    .border_color(color(style::COMMENT_ACCENT))
                                    .children(group.comments.iter().enumerate().map(
                                        move |(at, entry)| {
                                            card_entry(
                                                entry,
                                                format!("comments-entry-{index}-{at}"),
                                            )
                                        },
                                    )),
                            )
                    })),
            )
        })
        .into_any_element()
}

#[cfg(test)]
#[path = "comments_tests.rs"]
mod tests;
