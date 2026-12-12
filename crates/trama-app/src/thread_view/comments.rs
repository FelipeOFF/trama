//! Comments on the transcript (#177), as in the reference: with an excerpt of the transcript
//! selected, typing opens a comment on it, as "Comment on Selection" and ⌥⌘M do.
//!
//! While the person writes, the excerpt is underlined on the accent's tint and a card under it
//! holds the comment, with the person's avatar, and the edit and "Turn Into Note" icons at its
//! right. The person may leave several comments on different excerpts (#196); they also show in
//! a stack above the composer (`pending_comments.rs`). The send keys, in the card, in the stack or
//! in the composer, send the composer's text with every comment not sent (L133), "Send Comment to
//! Fork" sends them to a new fork, and ⎋ in a card or an item takes that comment out, for ⌘Z to
//! bring back.
//! Once delivered, the card stays under the excerpt with the comment's chain, the agent's
//! `<comment-reply>` answers included.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use editor::{Editor, EditorEvent, display_map::BlockContext};
use gpui::{
    Entity, FocusHandle, Focusable as _, HighlightStyle, KeyContext, Stateful, Subscription,
    UnderlineStyle, WeakEntity,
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
    text_rows(text, CARD_LINE_CHARS)
}

fn text_rows(text: &str, line_chars: usize) -> usize {
    text.lines()
        .map(|line| line.chars().count().div_ceil(line_chars).max(1))
        .sum::<usize>()
        .max(1)
}

/// About how wide a character of a comment is, to size a card narrower than the transcript's.
const CARD_CHAR_WIDTH: f32 = 7.5;
/// The card's own room around its text: the avatar, the icons and the padding.
const CARD_CHROME_WIDTH: f32 = 96.;

/// A comment the person writes on an excerpt of the transcript and has not sent (#196): its card
/// under the excerpt and its item in the stack above the composer show the same text.
pub(super) struct PendingComment {
    /// The card's and the item's key, unique in the view.
    pub(super) key: String,
    /// The excerpt and the chain the comment continues; the comment itself is the editor's text.
    pub(super) group: CommentGroup,
    pub(super) editor: Entity<Editor>,
    /// The focus of the comment's item in the stack.
    pub(super) item: FocusHandle,
    _subscription: Subscription,
}

/// A comment the person took out with ⎋, for ⌘Z to bring back while the draft is as it was.
pub(super) struct RemovedComment {
    group: CommentGroup,
    draft: String,
}

/// The comments the person writes and has not sent, with the ones she took out and the stack's
/// fold, local to the view as the reference's `set_comments_summary_fold`.
#[derive(Default)]
pub(super) struct PendingComments {
    pub(super) list: Vec<PendingComment>,
    pub(super) removed: Vec<RemovedComment>,
    pub(super) folded: bool,
    /// The one the person wrote or focused last, which the actions without a key act on.
    pub(super) active: Option<String>,
    serial: u64,
    /// The rows the cards and the stack were laid out with.
    rows: Vec<u32>,
}

/// A card under an excerpt: the comment being written, or a delivered one with its chain.
#[derive(Clone)]
pub struct CommentCard {
    pub(super) id: String,
    pub(super) chain: Vec<CommentEntry>,
    pub(super) editor: Option<Entity<Editor>>,
    pub(super) hidden: bool,
    /// Whether the card offers "Turn Into Note", which only an excerpt of the transcript takes.
    pub(super) note: bool,
    pub(super) view: WeakEntity<ThreadView>,
}

impl std::fmt::Debug for CommentCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommentCard")
            .field("id", &self.id)
            .field("chain", &self.chain)
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

impl CommentCard {
    /// The card's key, the same as its comment's item in the stack.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The editor of the comment being written, if the card has one.
    pub const fn editor(&self) -> Option<&Entity<Editor>> {
        self.editor.as_ref()
    }

    /// Whether the card shows folded under its indicator.
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// The rows of the card, in lines of its view.
    pub fn rows(&self, cx: &App) -> u32 {
        self.rows_for(CARD_LINE_CHARS, cx)
    }

    /// The rows of the card when it is `width` wide (#208): a narrow tab wraps its text more.
    pub fn rows_within(&self, width: Pixels, cx: &App) -> u32 {
        let room = (f32::from(width) - CARD_CHROME_WIDTH).max(0.) / CARD_CHAR_WIDTH;
        // A whole number of characters, from a width that fits a card.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let chars = room.floor() as usize;
        self.rows_for(chars.clamp(12, CARD_LINE_CHARS), cx)
    }

    fn rows_for(&self, line_chars: usize, cx: &App) -> u32 {
        if self.hidden {
            return 1;
        }
        let chain: usize = self
            .chain
            .iter()
            .map(|entry| text_rows(&entry.text, line_chars))
            .sum();
        let typed = self
            .editor
            .as_ref()
            .map_or(0, |editor| text_rows(&editor.read(cx).text(cx), line_chars));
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
    /// Whether the person has comments on the transcript she has not sent.
    pub const fn composing_comment(&self) -> bool {
        !self.pending.list.is_empty()
    }

    /// The comment the actions without a key act on: the one written or focused last.
    fn active_comment(&self) -> Option<&PendingComment> {
        self.pending
            .active
            .as_ref()
            .and_then(|key| self.pending.list.iter().find(|pending| pending.key == *key))
            .or_else(|| self.pending.list.last())
    }

    pub(super) fn pending_comment(&self, key: &str) -> Option<&PendingComment> {
        self.pending.list.iter().find(|pending| pending.key == key)
    }

    /// The text of the comment written or focused last.
    pub fn comment_text(&self, cx: &App) -> Option<String> {
        self.active_comment()
            .map(|pending| pending.editor.read(cx).text(cx))
    }

    /// The excerpt the comment written or focused last is about.
    pub fn comment_quote(&self) -> Option<&str> {
        self.active_comment()
            .map(|pending| pending.group.quote.as_str())
    }

    /// The comments not sent, in the order of their excerpts in the document, as the stack shows
    /// them: each one's key, excerpt and text.
    pub fn pending_comments(&self, cx: &App) -> Vec<(String, String, String)> {
        self.ordered_pending()
            .into_iter()
            .map(|pending| {
                (
                    pending.key.clone(),
                    pending.group.quote.clone(),
                    pending.editor.read(cx).text(cx),
                )
            })
            .collect()
    }

    /// The comments not sent, in the order of their excerpts in the document, as the reference's
    /// `compare_chains`; one whose excerpt is not in view goes last.
    pub(super) fn ordered_pending(&self) -> Vec<&PendingComment> {
        let mut ordered: Vec<&PendingComment> = self.pending.list.iter().collect();
        // The comments on files and diffs follow the transcript's, by file and place (#208).
        ordered.sort_by_key(|pending| {
            let file = pending
                .group
                .file
                .as_ref()
                .map(|excerpt| (excerpt.root.clone(), excerpt.path.clone(), excerpt.start));
            (
                self.document
                    .message_range(pending.group.message)
                    .filter(|_| file.is_none())
                    .map_or(usize::MAX, |range| range.start),
                file,
                pending.group.offset,
            )
        });
        ordered
    }

    /// Where the focus is among the comments not sent: the comment's key, and whether it is on
    /// its item in the stack rather than in its card.
    pub fn focused_comment(&self, window: &Window, cx: &App) -> Option<(String, bool)> {
        self.pending.list.iter().find_map(|pending| {
            if pending.item.is_focused(window) {
                Some((pending.key.clone(), true))
            } else if pending.editor.focus_handle(cx).is_focused(window) {
                Some((pending.key.clone(), false))
            } else {
                None
            }
        })
    }

    /// Whether the stack is folded under its heading.
    pub const fn pending_comments_folded(&self) -> bool {
        self.pending.folded
    }

    /// The ⌄ of the stack: folds it under its heading, or opens it.
    pub fn toggle_pending_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending.folded = !self.pending.folded;
        self.refresh_comments(window, cx);
    }

    /// "Comment on Selection" (⌥⌘M): opens a comment on the selected excerpt; with the caret on
    /// an excerpt with a comment, goes to its card.
    pub fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_range(cx);
        if let Some(key) = self.pending_at(&selected) {
            self.focus_comment(&key, window, cx);
            return;
        }
        if selected.is_empty() {
            if let Some(thread) = self.comment_at(selected.start) {
                self.reply_to_comment(&card_id(thread), window, cx);
            } else {
                self.edit_comment(window, cx);
            }
            return;
        }
        self.open_comment(selected, "", Vec::new(), window, cx);
    }

    /// The comment not sent whose excerpt is the selection, or holds the caret.
    fn pending_at(&self, selected: &Range<usize>) -> Option<String> {
        self.pending.list.iter().rev().find_map(|pending| {
            let range = self.locate_group(&pending.group)?;
            let found = if selected.is_empty() {
                range.contains(&selected.start)
            } else {
                range == *selected
            };
            found.then(|| pending.key.clone())
        })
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
        self.start_comment(group, text, true, window, cx);
        if let Some(key) = self.pending.active.clone() {
            self.keep_comment_draft(&key, cx);
        }
        self.refresh_comments(window, cx);
        true
    }

    /// Opens the card of a comment on `group` with `text` typed; `focus` moves the person to it.
    pub(super) fn start_comment(
        &mut self,
        group: CommentGroup,
        text: &str,
        focus: bool,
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
        let key = format!("pending-{}", self.pending.serial);
        self.pending.serial += 1;
        let watched = key.clone();
        let subscription =
            cx.subscribe_in(
                &editor,
                window,
                move |this, _, event, window, cx| match event {
                    EditorEvent::Edited { .. } => {
                        this.resize_comment(window, cx);
                        this.keep_comment_draft(&watched, cx);
                    }
                    EditorEvent::Focused => this.pending.active = Some(watched.clone()),
                    _ => {}
                },
            );
        if focus {
            window.focus(&editor.focus_handle(cx), cx);
        }
        self.pending.active = Some(key.clone());
        self.pending.list.push(PendingComment {
            key,
            group,
            editor,
            item: cx.focus_handle(),
            _subscription: subscription,
        });
    }

    /// The comments not sent as they go: each group with its comment written last, in the order
    /// of the document; a blank comment is none.
    fn written_comments(&self, cx: &App) -> Vec<CommentGroup> {
        self.ordered_pending()
            .into_iter()
            .filter_map(|pending| {
                let text = pending.editor.read(cx).text(cx).trim().to_owned();
                (!text.is_empty()).then(|| self.with_comment(&pending.group, text))
            })
            .collect()
    }

    fn with_comment(&self, group: &CommentGroup, text: String) -> CommentGroup {
        let mut group = group.clone();
        group
            .comments
            .push(CommentEntry::new(self.person.to_string(), text));
        group
    }

    /// Keeps the comments being written with the thread, so they come back when the thread opens
    /// again (L87); a blank one is none.
    pub(super) fn keep_comment_draft(&self, key: &str, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_comment(key) else {
            return;
        };
        let text = pending.editor.read(cx).text(cx).trim().to_owned();
        let group = (!text.is_empty()).then(|| self.with_comment(&pending.group, text));
        self.store.update(cx, |store, _| {
            store.keep_comment_draft(&pending.group, group);
        });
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
            file: None,
        })
    }

    /// Opens a comment on the selection when the person types on it, with what she typed; whether
    /// it opened one. The comments not sent stay: each excerpt takes its own.
    pub(super) fn comment_by_typing(
        &mut self,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.editing.is_some() {
            return false;
        }
        let selected = self.selected_range(cx);
        if selected.is_empty() || selected.end > self.document.text.len() {
            return false;
        }
        if let Some(key) = self.pending_at(&selected) {
            self.focus_comment(&key, window, cx);
            if let Some(pending) = self.pending_comment(&key) {
                pending
                    .editor
                    .update(cx, |editor, cx| editor.insert(typed, window, cx));
            }
            return true;
        }
        self.open_comment(selected, typed, Vec::new(), window, cx)
    }

    /// The edit icon of a delivered comment: a new comment that continues its chain, or the one
    /// that already does.
    fn reply_to_comment(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        let Some(delivered) = self
            .delivered_comments
            .threads
            .iter()
            .find(|thread| card_id(thread) == id)
            .cloned()
        else {
            return;
        };
        let replying = self
            .pending
            .list
            .iter()
            .find(|pending| pending.group.same_chain(&delivered.group))
            .map(|pending| pending.key.clone());
        if let Some(key) = replying {
            self.focus_comment(&key, window, cx);
            return;
        }
        let group = CommentGroup {
            comments: delivered.chain(),
            ..delivered.group
        };
        self.start_comment(group, "", true, window, cx);
        self.refresh_comments(window, cx);
    }

    pub(super) fn on_view_comment(
        &mut self,
        _: &super::ViewComment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.view_pending_comment(window, cx)
            && !self.view_comment(window, cx)
            && !self.open_subagent_at_caret(false, cx)
        {
            cx.propagate();
        }
    }

    /// ⌥↩ on a comment not sent, as the reference's `navigate_comment`: from its card to its
    /// item in the stack, from the item to the excerpt, and from the excerpt to the card.
    fn view_pending_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing.is_some() {
            return false;
        }
        let in_card = self
            .pending
            .list
            .iter()
            .find(|pending| pending.editor.focus_handle(cx).is_focused(window))
            .map(|pending| pending.key.clone());
        if let Some(key) = in_card {
            self.show_pending_item(&key, window, cx);
            return true;
        }
        let in_item = self
            .pending
            .list
            .iter()
            .find(|pending| pending.item.is_focused(window))
            .map(|pending| pending.key.clone());
        if let Some(key) = in_item {
            self.reveal_pending_excerpt(&key, window, cx);
            return true;
        }
        if !self.editor.focus_handle(cx).is_focused(window) {
            return false;
        }
        let selected = self.selected_range(cx);
        match self.pending_at(&selected) {
            Some(key) => {
                self.focus_comment(&key, window, cx);
                true
            }
            None => false,
        }
    }

    /// Moves the person to the comment's item in the stack, which opens if folded.
    pub fn show_pending_item(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .pending_comment(key)
            .map(|pending| pending.item.clone())
        else {
            return;
        };
        self.pending.active = Some(key.to_owned());
        if self.pending.folded {
            self.pending.folded = false;
            self.refresh_comments(window, cx);
        }
        // The stack sits above the composer, at the end of the thread.
        self.editor.update(cx, |editor, cx| {
            editor.move_to_end(&editor::actions::MoveToEnd, window, cx);
        });
        window.focus(&item, cx);
        cx.notify();
    }

    /// Selects the excerpt of the comment in the transcript, as a click on its item does.
    pub fn reveal_pending_excerpt(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self
            .pending_comment(key)
            .map(|pending| pending.group.clone())
        else {
            return;
        };
        if let Some(excerpt) = &group.file {
            self.pending.active = Some(key.to_owned());
            Self::reveal_file_excerpt(excerpt, cx);
            return;
        }
        let Some(range) = self
            .locate_group(&group)
            .or_else(|| self.expand_excerpt(group.message, &group.quote, group.offset, window, cx))
        else {
            self.show_pending_item(key, window, cx);
            return;
        };
        self.pending.active = Some(key.to_owned());
        window.focus(&self.editor.focus_handle(cx), cx);
        self.select_transcript(range, window, cx);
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
        if let Some(key) = self.active_comment().map(|pending| pending.key.clone()) {
            self.focus_comment(&key, window, cx);
        }
    }

    /// Moves the person to the text of the comment's card.
    pub fn focus_comment(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self
            .pending_comment(key)
            .map(|pending| pending.editor.clone())
        {
            self.pending.active = Some(key.to_owned());
            window.focus(&editor.focus_handle(cx), cx);
        }
    }

    /// Replaces the text of the comment written or focused last, as if the person typed it.
    pub fn set_comment_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = self.active_comment() {
            pending
                .editor
                .update(cx, |editor, cx| editor.set_text(text, window, cx));
        }
    }

    /// ⎋ on a comment: takes out the one written or focused last.
    pub fn cancel_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active_comment().map(|pending| pending.key.clone()) {
            self.cancel_pending(&key, window, cx);
        }
    }

    /// ⎋ in a comment's card or its item in the stack, as the reference's `cancel_comment`: takes
    /// that comment out, for ⌘Z to bring back, and hands the focus to the composer.
    pub fn cancel_pending(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self
            .pending
            .list
            .iter()
            .position(|pending| pending.key == key)
        else {
            return;
        };
        let pending = self.pending.list.remove(at);
        let text = pending.editor.read(cx).text(cx);
        if !text.trim().is_empty() {
            self.pending.removed.push(RemovedComment {
                group: self.with_comment(&pending.group, text),
                draft: self.draft_text(cx),
            });
        }
        if self.pending.active.as_deref() == Some(key) {
            self.pending.active = None;
        }
        self.store.update(cx, |store, _| {
            store.keep_comment_draft(&pending.group, None);
        });
        window.focus(&self.editor.focus_handle(cx), cx);
        self.refresh_comments(window, cx);
    }

    /// ⌘Z in the composer right after ⎋ took a comment out: brings the comment back, while the
    /// draft is as it was then; otherwise the editor undoes its own edits.
    pub(super) fn undo_cancel_comment(
        &mut self,
        _: &editor::actions::Undo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        let draft = self.draft_text(cx);
        if self
            .pending
            .removed
            .last()
            .is_none_or(|removed| removed.draft != draft)
        {
            return;
        }
        cx.stop_propagation();
        let Some(mut removed) = self.pending.removed.pop() else {
            return;
        };
        let text = removed
            .group
            .comments
            .pop()
            .map(|entry| entry.text)
            .unwrap_or_default();
        self.start_comment(removed.group, &text, false, window, cx);
        if let Some(key) = self.pending.active.clone() {
            self.keep_comment_draft(&key, cx);
        }
        self.refresh_comments(window, cx);
    }

    pub(super) fn restore_rejected_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        let groups = self
            .store
            .update(cx, |store, _| store.take_rejected_comments());
        if groups.is_empty() {
            return;
        }
        for mut group in groups {
            if self
                .pending
                .list
                .iter()
                .any(|pending| pending.group.same_chain(&group))
            {
                continue;
            }
            if let Some(entry) = group.comments.pop() {
                self.start_comment(group, &entry.text, false, window, cx);
            }
        }
        self.refresh_comments(window, cx);
    }

    /// The comments as they go with the message, in the order of the document: the blank ones
    /// are dropped, as the reference's `remove_empty_unsubmitted_comments`. The store keeps the
    /// ones that go until the message is delivered.
    pub(super) fn take_comments(&mut self, cx: &mut Context<Self>) -> Vec<CommentGroup> {
        let groups = self.written_comments(cx);
        for group in &groups {
            self.store.update(cx, |store, _| {
                store.keep_comment_draft(group, Some(group.clone()));
            });
        }
        self.pending.list.clear();
        self.pending.active = None;
        self.pending.removed.clear();
        groups
    }

    /// Whether some comment not sent has text, so the send keys have something to send with an
    /// empty draft, as the reference's `has_sendable_content`.
    pub(super) fn has_written_comment(&self, cx: &App) -> bool {
        self.pending
            .list
            .iter()
            .any(|pending| !pending.editor.read(cx).text(cx).trim().is_empty())
    }

    /// The send keys in a comment's card or its item in the stack (L133): they send the whole
    /// turn, the composer's text with every comment not sent, as the composer's do.
    pub fn send_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(window, cx);
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// "Send Comment to Fork": a new fork of the thread opens with the composer's text and every
    /// comment not sent, as "Send to Fork" in the composer.
    pub fn send_comment_to_fork(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_to_fork(window, cx);
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// "Turn Into Note" on the comment written or focused last.
    pub fn turn_comment_into_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active_comment().map(|pending| pending.key.clone()) {
            self.turn_pending_into_note(&key, window, cx);
        }
    }

    /// "Turn Into Note": highlights the excerpt with the comment as its note, which the agent
    /// does not get.
    pub fn turn_pending_into_note(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self
            .pending
            .list
            .iter()
            .position(|pending| pending.key == key)
        else {
            return;
        };
        if self.pending.list[at].group.file.is_some() {
            return;
        }
        let pending = self.pending.list.remove(at);
        let note = pending.editor.read(cx).text(cx);
        let group = self.with_comment(&pending.group, note.trim().to_owned());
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

    /// Lays the cards and the stack out again when a comment being written takes more or fewer
    /// rows, and draws the stack's copy of its text.
    fn resize_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<u32> = self
            .pending_cards(cx)
            .iter()
            .map(|card| card.rows(cx))
            .chain(std::iter::once(self.pending_stack_rows(cx)))
            .collect();
        if self.pending.rows != rows {
            self.pending.rows = rows;
            self.refresh_comments(window, cx);
        }
        self.editor.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(super) fn refresh_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rendered.invalidate();
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        cx.notify();
    }

    fn pending_cards(&self, cx: &Context<Self>) -> Vec<CommentCard> {
        self.pending
            .list
            .iter()
            .map(|pending| CommentCard {
                id: pending.key.clone(),
                chain: pending.group.comments.clone(),
                editor: Some(pending.editor.clone()),
                hidden: false,
                note: pending.group.file.is_none(),
                view: cx.entity().downgrade(),
            })
            .collect()
    }

    /// Where each comment's excerpt shows in the transcript, with its card: the ones being
    /// written and the delivered ones whose excerpt is in view.
    pub(super) fn comment_cards(&self, cx: &Context<Self>) -> Vec<(Range<usize>, CommentCard)> {
        if self.editing.is_some() {
            return Vec::new();
        }
        let view = cx.entity().downgrade();
        let threads = self.store.read(cx).comment_threads();
        let mut cards: Vec<_> = threads
            .iter()
            .filter(|thread| {
                !self
                    .pending
                    .list
                    .iter()
                    .any(|pending| thread.group.same_chain(&pending.group))
            })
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
                        note: false,
                        view: view.clone(),
                    },
                ))
            })
            .collect();
        // The cards under one line follow the order of their excerpts.
        let cards_of_pending = self.pending_cards(cx);
        for pending in self.ordered_pending() {
            if let Some(range) = self.locate_group(&pending.group)
                && let Some(card) = cards_of_pending.iter().find(|card| card.id == pending.key)
            {
                cards.push((range, card.clone()));
            }
        }
        cards
    }

    pub(super) fn locate_group(&self, group: &CommentGroup) -> Option<Range<usize>> {
        self.document.locate_comment(group)
    }

    /// The delivered comment chains of the thread, as the transcript's cards show them.
    pub fn comment_threads(&self, cx: &App) -> Vec<CommentThread> {
        self.store.read(cx).comment_threads().to_vec()
    }
}

pub(super) fn card_id(thread: &CommentThread) -> String {
    thread.group.id.map_or_else(
        || format!("{}-{}", thread.group.message, thread.group.offset),
        |id| id.to_string(),
    )
}

fn summary_key(thread: &CommentThread) -> String {
    format!("comments-{}", thread.delivered_in)
}

/// The underline and tint of a commented excerpt, in the comments' accent.
pub fn commented_style() -> HighlightStyle {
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
pub(super) fn card_avatar(agent: bool) -> impl IntoElement {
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
                        view.focus_comment(&id, window, cx);
                    } else {
                        view.reply_to_comment(&id, window, cx);
                    }
                })
                .ok();
        },
    );
    let note_view = card.view.clone();
    let note_key = card.id.clone();
    let note = (card.editor.is_some() && card.note).then(|| {
        icon_button("note", IconName::Download, TURN_INTO_NOTE).on_mouse_down(
            gpui::MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                note_view
                    .update(cx, |view, cx| {
                        view.turn_pending_into_note(&note_key, window, cx);
                    })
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

/// The comment actions of the card's keys: send the turn, send it to a fork, and cancel or
/// "Turn Into Note" the card's comment.
fn with_comment_actions(
    card: Stateful<Div>,
    view: &WeakEntity<ThreadView>,
    key: &str,
) -> Stateful<Div> {
    let on = |action: fn(&mut ThreadView, &mut Window, &mut Context<ThreadView>)| {
        let view = view.clone();
        move |window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| action(view, window, cx)).ok();
        }
    };
    let on_key = |action: fn(&mut ThreadView, &str, &mut Window, &mut Context<ThreadView>)| {
        let (view, key) = (view.clone(), key.to_owned());
        move |window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| action(view, &key, window, cx))
                .ok();
        }
    };
    let (send, fork, cancel, note) = (
        on(ThreadView::send_comment),
        on(ThreadView::send_comment_to_fork),
        on_key(ThreadView::cancel_pending),
        on_key(ThreadView::turn_pending_into_note),
    );
    card.on_action(move |_: &SendComment, window, cx| send(window, cx))
        .on_action(move |_: &SendCommentToSubthread, window, cx| fork(window, cx))
        .on_action(move |_: &CancelComment, window, cx| cancel(window, cx))
        .on_action(move |_: &TurnCommentIntoNote, window, cx| note(window, cx))
}

/// The card of a comment under its excerpt: the accent's bar at its left, each comment of the
/// chain with its avatar, the comment being written, and the edit and "Turn Into Note" icons.
pub(super) fn render_comment_card(card: &CommentCard, cx: &mut BlockContext) -> AnyElement {
    render_card(
        card,
        cx.margins.gutter.full_width(),
        cx.line_height,
        px(super::REQUEST_WIDTH),
        cx.app,
    )
}

/// The widest a card is, as in the transcript, and no wider than `room`.
pub fn card_width(room: Pixels) -> Pixels {
    room.min(px(super::REQUEST_WIDTH)).max(px(160.))
}

/// The card, `left` of its view's left edge, on rows `line_height` tall and `width` wide: under
/// its excerpt in the transcript, in a file tab or in the diff (#208).
pub fn render_card(
    card: &CommentCard,
    left: Pixels,
    line_height: Pixels,
    width: Pixels,
    app: &App,
) -> AnyElement {
    if card.hidden {
        return h_flex()
            .pl(left)
            .h(line_height)
            .child(delivered_indicator(card))
            .into_any_element();
    }
    let sends_with_modifier = card
        .view
        .upgrade()
        .is_none_or(|view| view.read(app).sends_with_modifier());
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
        .pl(left)
        .pr_4()
        .py_0p5()
        .w_full()
        .child(
            with_comment_actions(body, &card.view, &card.id)
                // A width of its own: the editor of a comment being written has none to give.
                .w(width)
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
                                            .debug_selector({
                                                let id = card.id.clone();
                                                move || format!("comment-editor-{id}")
                                            })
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

/// The message's groups with the chain each shows: a comment on a file has no excerpt in the
/// transcript, so its chain, with the agent's replies, shows here with its place (#208).
fn shown_groups(
    comments: &Comments,
    view: &WeakEntity<ThreadView>,
    app: &App,
) -> Vec<(CommentGroup, Vec<CommentEntry>, Option<String>)> {
    let threads = view.upgrade().map_or_else(
        || Arc::from(Vec::new()),
        |view| view.read(app).store.read(app).comment_threads().clone(),
    );
    comments
        .groups
        .iter()
        .map(|group| match &group.file {
            Some(excerpt) => {
                let chain = threads
                    .iter()
                    .find(|thread| thread.group.same_chain(group))
                    .map_or_else(|| group.comments.clone(), CommentThread::chain);
                let place = format!("{}:{}", excerpt.path, excerpt.start.line);
                (group.clone(), chain, Some(place))
            }
            None => (group.clone(), group.comments.clone(), None),
        })
        .collect()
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
    let groups = shown_groups(comments, &view, cx.app);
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
                    .children(groups.into_iter().enumerate().map(
                        |(index, (group, chain, place))| {
                            v_flex()
                                .gap_1()
                                .children(place.map(|place| {
                                    div()
                                        .debug_selector(move || format!("comments-file-{index}"))
                                        .font_family(".ZedMono")
                                        .child(
                                            Label::new(place)
                                                .size(LabelSize::Small)
                                                .color(Color::Muted),
                                        )
                                }))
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
                                        .children(chain.iter().enumerate().map(
                                            move |(at, entry)| {
                                                card_entry(
                                                    entry,
                                                    format!("comments-entry-{index}-{at}"),
                                                )
                                            },
                                        )),
                                )
                        },
                    )),
            )
        })
        .into_any_element()
}

#[cfg(test)]
#[path = "comments_tests.rs"]
mod tests;
