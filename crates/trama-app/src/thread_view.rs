//! The open thread (images 3 and 8), on Zed's `editor` (L24, L41).
//!
//! One document holds the transcript (read-only) and the draft (editable) at its end, and the
//! markdown is rendered as the person types (L17).
//!
//! The transcript comes from the thread's [`ThreadStore`]; its thinking and its groups of
//! actions are lines the view swaps for blocks that open on a click.
//!
//! An earlier prompt of the person is edited in place, as in the reference: typing in it moves
//! it into an editable buffer between the read-only parts around it, with the warning that
//! sending removes the later messages, and ⎋ puts it back as it was. The bar below holds the
//! thread's checkout and branch, and the send button, which turns into Stop while a turn runs.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use editor::{
    Editor, EditorEvent, HighlightKey, ToOffset as _, actions::MoveToEnd,
    display_map::CustomBlockId, scroll::Autoscroll,
};
use gpui::{Entity, EventEmitter, ExternalPaths, Focusable as _, KeyContext, Subscription};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenuHandle};

use crate::attention::RequestCard;
use crate::composer_settings::ComposerSettings;
use crate::markdown::{caret_line, preview_document};
use crate::style::{self, color};
use crate::terminal::ThreadTerminalsEvent;
use crate::thread_store::{STALE_EDIT, ThreadStore};
use crate::transcript::{Block, Document, located_entries};
use crate::{
    AddComment, AddProject, CancelGeneration, HighlightSelection, HighlightSelectionWithNote,
    OpenInteractiveShell, OpenLinkAtCursor, SendMessage, SendMessageToFork, ViewComment,
};

/// A link of the transcript to a file of the checkout, which opens in a file tab (#200).
pub(crate) struct CheckoutFileOpened {
    pub file: crate::file_tab::FileRef,
    /// The row of the link's `#L42` anchor, counted from zero.
    pub row: Option<u32>,
}

impl EventEmitter<CheckoutFileOpened> for ThreadView {}

mod agent_menus;
mod attached_projects;
mod avatar_caret;
mod block_render;
mod blocks;
mod caret;
mod comments;
mod composer_bar;
mod drawings;
mod edit_prompt;
mod effort_menu;
mod file_comments;
mod file_markdown;
mod fork_introduction;
mod images;
mod land_menu;
mod links;
mod model_picker;
mod parts;
mod pending_comments;
mod prefixes;
mod rail;
mod requests;
mod select_all;
mod send_menu;
mod subagents;
mod terminals;
mod thread_menu;
mod vim_search;
mod work_in;
pub use agent_menus::{AGENT_OPTIONS, AgentMenu, MODE};
pub use attached_projects::{
    ADD_PROJECT_TO_THREAD, NO_PROJECTS_FOUND, OPEN_GIT_PROJECT, REMOVE_PROJECT, SEARCH_PROJECTS,
};
use block_render::{render_notice, render_usage_limit};
pub(crate) use blocks::file_comment_block;
use blocks::{BlockKind, MarkdownPass, apply_preview};
use comments::DeliveredComments;
pub(crate) use comments::comment_text_rows;
pub use comments::{
    COMMENT_CONTEXT, COMMENT_PLACEHOLDER, COMMENT_SENDS_WITH_ENTER, COMMENT_SENDS_WITH_MODIFIER,
    EDIT_COMMENT, TURN_INTO_NOTE, TURN_INTO_NOTE_DESCRIPTION,
};
pub use comments::{CommentCard, card_width, commented_style, render_card};
use comments::{PendingComments, render_comment_card, render_comments};
pub use composer_bar::{
    AUTOMATIC_COMPACTION, BreakdownRow, COMPACT_AT, COMPACT_NOW, COMPACTING, CONTEXT_UNAVAILABLE,
    HIDE_CONTEXT_BREAKDOWN, SOFT_COMPACTION, VIEW_CONTEXT_BREAKDOWN, breakdown_rows, byte_size,
    percent, tokens, trigger_share, usage_description, used_share,
};
use drawings::{DiagramKeyContext, Drawings, ShownDrawing, drawing_keys, render_drawing};
pub use edit_prompt::{EDIT_WARNING, EDIT_WARNING_TITLE};
use edit_prompt::{Editing, after};
pub use effort_menu::{DEFAULT_EFFORT, THINKING_EFFORT, effort_label};
pub(crate) use file_comments::FileCommentLayout;
pub use file_comments::{FileCommentCard, file_comment_cards};
pub use file_markdown::{LiveMarkdown, prose_style};
use fork_introduction::remember_fork_introduction;
pub use fork_introduction::{FORK_INTRODUCTION, FORK_INTRODUCTION_TITLE, set_fork_introduction};
pub use images::UNSUPPORTED_IMAGE;
use images::{IMAGE_ROWS, ImageState, ShownImage, THUMBNAIL_ROWS, image_source, render_image};
pub use land_menu::{
    CREATE_MERGE_SKILL, CREATE_MERGE_SKILL_DESCRIPTION, FINDING_MERGE_SKILLS, MERGE, MERGE_CHANGES,
    MERGE_DESCRIPTION, RETRY_FINDING_MERGE_SKILLS, RUNS_MERGE_SKILL, SKILL_DISCOVERY_FAILED,
    SUBMIT_DRAFT_FIRST, WAIT_FOR_RESPONSE, merge_button,
};
pub use model_picker::{
    FAVORITES, MODELS, MODELS_LOADING, ModelPicker, NO_FAVORITES, NO_MATCHING_MODELS, NO_MODELS,
    OTHER_AGENTS, Pane as PickerPane, SELECT_A_MODEL, SELECT_A_SOURCE, SELECT_MODEL, SourceKey,
    TRAMA_AGENT,
};
use parts::Parts;
pub use pending_comments::PENDING_ITEM_CONTEXT;
use pending_comments::{PendingStack, render_pending_stack};
use prefixes::PickerState;
use rail::RailState;
use requests::RequestForms;
pub use subagents::{
    CLICK_TO_OPEN_AS_PRIMARY, CLICK_TO_OPEN_IN_TAB, STOP_SUBAGENT, SUBAGENTS, opens_in_tab,
    subagent_icon,
};
use terminals::{
    FOLDED_TERMINAL_BLOCK_ROWS, TERMINAL_BLOCK_ROWS, TerminalBlocks, TranscriptTerminals,
    render_terminal,
};
pub use thread_menu::{HIGHLIGHT_NOTE_CONTEXT, START_REVIEW_DESCRIPTION};
use thread_menu::{PendingNote, ThreadMenu};
pub(crate) use vim_search::vim_message;
pub use vim_search::{PATTERN_NOT_FOUND, VIM_SEARCH_CONTEXT};
pub use work_in::{
    ISOLATED_CHECKOUT, ISOLATED_CHECKOUT_DESCRIPTION, LOCAL_CHECKOUT, LOCAL_CHECKOUT_DESCRIPTION,
    WORK_IN, WORK_IN_LOCKED,
};

/// Rows taken by a rendered heading, so its larger text fits.
const HEADING_ROWS: u32 = 2;
/// The person's avatar, and the space between it and the text of her message.
const AVATAR_SIZE: Pixels = px(20.);
const AVATAR_GAP: Pixels = px(12.);
/// Width of a request's card, as the column of the transcript.
const REQUEST_WIDTH: f32 = 640.0;
const PROSE_FONT: &str = ".ZedSans";
const CODE_FONT: &str = ".ZedMono";
const PROSE_FONT_SIZE: f32 = 15.0;
const CODE_FONT_SIZE: f32 = 13.0;

/// Tags the folds that hide markdown markers, so a new pass removes only them.
struct MarkdownFold;

/// The highlight keys of the rendered markdown. The editor's key enum is closed, so the view
/// borrows its indexed variant for styled spans.
const STRONG: HighlightKey = HighlightKey::ConsoleAnsiHighlight(0);
const EMPHASIS: HighlightKey = HighlightKey::ConsoleAnsiHighlight(1);
const CODE: HighlightKey = HighlightKey::ConsoleAnsiHighlight(2);
const RAW_HEADING: HighlightKey = HighlightKey::ConsoleAnsiHighlight(3);
const LINK: HighlightKey = HighlightKey::ConsoleAnsiHighlight(4);
const MUTED: HighlightKey = HighlightKey::ConsoleAnsiHighlight(5);
/// The excerpts of the thread's highlights (#149), tinted in the transcript.
const HIGHLIGHTED: HighlightKey = HighlightKey::ConsoleAnsiHighlight(6);
/// The excerpts of the thread's comments (#177), underlined in the transcript.
const COMMENTED: HighlightKey = HighlightKey::ConsoleAnsiHighlight(7);

/// The key context of the view, with the mode of the send keys the bindings pick from.
pub const KEY_CONTEXT: &str = "ThreadView";
pub const SEND_WITH_MODIFIER_CONTEXT: &str = "SendMessageWithModifier";
pub const SEND_WITH_ENTER_CONTEXT: &str = "SendMessageWithEnter";

pub struct ThreadView {
    store: Entity<ThreadStore>,
    editor: Entity<Editor>,
    /// The buffers of the transcript, an edited prompt and the draft.
    parts: Parts,
    /// The transcript as the store gives it now.
    document: Document,
    editing: Option<Editing>,
    /// The folds the person opened or closed, by key.
    toggled: HashMap<String, bool>,
    /// The forms of the request cards that ask for fields.
    request_forms: RequestForms,
    /// The images of the draft and the transcript.
    images: ImageState,
    /// The Mermaid diagrams and the formulas of the document (#148), drawn or being drawn.
    drawings: Drawings,
    paste_attachment_chars: usize,
    blocks: Vec<CustomBlockId>,
    /// The block that draws the caret on the row of an avatar (#237).
    avatar_caret: Option<avatar_caret::CaretBlock>,
    /// The last markdown pass, so a pass runs only on a change.
    rendered: MarkdownPass,
    link_press: Option<gpui::Point<gpui::Pixels>>,
    settings_file: PathBuf,
    send_with_modifier: bool,
    send_menu_open: bool,
    /// The menu of the transcript a right click opened, with the message clicked (#142).
    thread_menu: Option<ThreadMenu>,
    /// The thread's inline terminals (#146), the ones the transcript shows and the composer bar's
    /// menu of them.
    terminals: TranscriptTerminals,
    /// The menu of "Add Project to Thread" (#150).
    add_project_menu:
        PopoverMenuHandle<crate::search_menu::SearchMenu<attached_projects::AddProjectDelegate>>,
    /// The menu of the Merge button in the title strip (#153).
    merge_menu: PopoverMenuHandle<ContextMenu>,
    /// The "Work In" menu of the checkout chip (#160).
    work_in_menu: PopoverMenuHandle<ContextMenu>,
    /// The composer bar's ring, model and runner menus (#151).
    bar: composer_bar::BarMenus,
    /// The `@` or `/` picker of the word at the caret (#147).
    picker: PickerState,
    /// The search of the composer's Vim mode (#160).
    vim_search: vim_search::VimSearch,
    /// The highlight that waits for the note the person types (#149).
    pending_note: Option<PendingNote>,
    /// The comments the person writes on excerpts of the transcript and has not sent (#177,
    /// #196).
    pending: PendingComments,
    delivered_comments: DeliveredComments,
    /// The bottom bar's list of the thread's subagents (#169).
    subagents_menu: subagents::SubagentsMenu,
    /// The rail of the messages beside the transcript (#171).
    rail: RailState,
    /// Who sends the thread's messages, as the card of the rail names them.
    person: SharedString,
    /// Whether the mentions list the people, which needs an account (L14, #173).
    mention_users: bool,
    subscriptions: Vec<Subscription>,
    _release_images: Subscription,
}

#[derive(Clone, Copy)]
enum DraftSend {
    Normal,
    Now,
    Fork,
}

impl std::fmt::Debug for ThreadView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadView")
            .field("document", &self.document)
            .field("send_with_modifier", &self.send_with_modifier)
            .finish_non_exhaustive()
    }
}

impl ThreadView {
    /// The view of the store's thread. The send keys come from the instance's settings file.
    pub fn new(
        store: Entity<ThreadStore>,
        settings_file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = Self::new_unfocused(store, settings_file, window, cx);
        window.focus(&view.editor.focus_handle(cx), cx);
        view
    }

    pub(crate) fn new_unfocused(
        store: Entity<ThreadStore>,
        settings_file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = store.read(cx).draft_buffer().clone();
        let parts = Parts::new(draft, cx);
        let editor = parts.editor(window, cx);
        let terminals = store.read(cx).terminals().clone();
        let subscriptions = vec![
            cx.observe_global_in::<crate::vim_mode::VimMode>(window, Self::vim_mode_changed),
            cx.observe_in(&terminals, window, |this, _, window, cx| {
                this.sync_terminals(window, cx);
            }),
            cx.subscribe_in(
                &terminals,
                window,
                |this, _, event, window, cx| match event {
                    ThreadTerminalsEvent::Opened(terminal) => {
                        this.sync_terminals(window, cx);
                        let id = terminal.read(cx).id();
                        this.focus_terminal(id, window, cx);
                    }
                },
            ),
            cx.subscribe_in(&editor, window, Self::on_editor_event),
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.sync_history(window, cx);
                this.restore_rejected_comment(window, cx);
                cx.notify();
            }),
            Self::intercept_edits(cx),
        ];
        let release_images = cx.on_release_in(window, |this, window, cx| {
            for image in this.drawings.release_all() {
                cx.drop_image(image, Some(window));
            }
        });
        let composer = ComposerSettings::load(&settings_file);
        remember_fork_introduction(composer.fork_introduction_acknowledged, cx);
        let mut this = Self {
            store,
            editor,
            parts,
            document: Document::default(),
            editing: None,
            toggled: HashMap::new(),
            request_forms: RequestForms::default(),
            images: ImageState::new(composer.image_display),
            drawings: Drawings::default(),
            paste_attachment_chars: composer.paste_attachment_chars,
            blocks: Vec::new(),
            avatar_caret: None,
            rendered: MarkdownPass::default(),
            link_press: None,
            settings_file,
            send_with_modifier: composer.send_with_modifier,
            send_menu_open: false,
            thread_menu: None,
            terminals: TranscriptTerminals::new(terminals),
            add_project_menu: PopoverMenuHandle::default(),
            merge_menu: PopoverMenuHandle::default(),
            work_in_menu: PopoverMenuHandle::default(),
            bar: composer_bar::BarMenus::default(),
            picker: PickerState::new(),
            vim_search: vim_search::VimSearch::default(),
            pending_note: None,
            pending: PendingComments::default(),
            delivered_comments: DeliveredComments::default(),
            subagents_menu: subagents::SubagentsMenu::default(),
            rail: RailState::default(),
            person: crate::account::FALLBACK_NAME.into(),
            mention_users: false,
            subscriptions,
            _release_images: release_images,
        };
        this.sync_terminals(window, cx);
        this.set_thread_menu(cx);
        this.set_excerpts(cx);
        this.sync_history(window, cx);
        this.editor
            .update(cx, |editor, cx| editor.move_to_end(&MoveToEnd, window, cx));
        this
    }

    /// A split keeps the same thread and draft, with its own selection and scroll position.
    pub(crate) fn split(view: &Entity<Self>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let view = view.read(cx);
        let (store, settings) = (view.store.clone(), view.settings_file.clone());
        let (person, mention_users) = (view.person.clone(), view.mention_users);
        cx.new(|cx| {
            let mut split = Self::new_unfocused(store, settings, window, cx);
            split.set_person(person);
            split.set_mention_users(mention_users);
            split
        })
    }

    /// The thread's store.
    pub const fn store(&self) -> &Entity<ThreadStore> {
        &self.store
    }

    /// The editor of the transcript and the composer.
    pub const fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    /// The composer's Vim mode, as Zed's Vim names it (`normal`, `insert`, `visual`…), or `None`
    /// when Vim mode is off.
    pub fn vim_mode(&self, window: &mut Window, cx: &mut App) -> Option<String> {
        self.editor
            .update(cx, |editor, cx| editor.key_context(window, cx))
            .get("vim_mode")
            .map(ToString::to_string)
    }

    /// The draft at the end of the transcript.
    pub fn draft_text(&self, cx: &App) -> String {
        self.parts.draft_text(cx)
    }

    /// Replaces the draft, as if the person typed it, with the caret at its end.
    pub fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.parts.draft.update(cx, |draft, cx| {
            draft.set_text(text, cx);
        });
        self.set_excerpts(cx);
        self.editor
            .update(cx, |editor, cx| editor.move_to_end(&MoveToEnd, window, cx));
        self.rendered.invalidate();
        self.render_markdown(window, cx);
    }

    /// The window has replaced this view. Only its new view can consume store updates.
    pub(crate) fn deactivate(&mut self) {
        self.subscriptions.clear();
        self.pending.list.clear();
    }

    /// The whole transcript: the old messages and the draft, as one document.
    pub fn transcript_text(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx)
    }

    /// The read-only part of the transcript as the view shows it.
    pub const fn document(&self) -> &Document {
        &self.document
    }

    /// The send button is enabled when the draft, or the prompt the person edits, has content,
    /// or a comment not sent has text (#196).
    pub fn can_send(&self, cx: &App) -> bool {
        if self.editing.is_some() {
            return !self.parts.edited.read(cx).text().trim().is_empty();
        }
        let comments = self.has_written_comment(cx);
        if comments && self.store.read(cx).sending_comments() {
            return false;
        }
        !self.draft_text(cx).trim().is_empty() || comments
    }

    /// Moves the focus to the composer, as a click on it does.
    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// Whether ⌘↩ sends and ↩ breaks the line, or ↩ sends.
    pub const fn sends_with_modifier(&self) -> bool {
        self.send_with_modifier
    }

    /// Puts the line in the draft at the caret, on a line of its own, or at the draft's end when
    /// the caret is elsewhere.
    fn insert_line(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_text(cx);
        let offset = self.caret_in_draft(cx).unwrap_or(draft.len());
        let before = draft.get(..offset).unwrap_or("");
        let mut text = String::new();
        if !before.is_empty() && !before.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
        self.put_caret_in_draft(offset, window, cx);
        self.editor
            .update(cx, |editor, cx| editor.insert(&text, window, cx));
        self.rendered.invalidate();
        self.render_markdown(window, cx);
        cx.notify();
    }

    /// Opens or folds the thinking or the group of actions with the key.
    pub fn toggle_fold(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .document
            .blocks
            .iter()
            .find_map(|placed| match &placed.block {
                Block::Fold {
                    key: found, open, ..
                }
                | Block::Comments {
                    key: found, open, ..
                } if found == key => Some(*open),
                _ => None,
            })
            .unwrap_or(false);
        self.toggled.insert(key.to_owned(), !open);
        self.sync_history(window, cx);
    }

    /// Sends the draft: it opens a turn or, with one running, enters the thread's queue. While
    /// the person edits an earlier prompt, it sends the edit.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.send_edit(window, cx);
            return;
        }
        self.submit_draft(DraftSend::Normal, window, cx);
    }

    /// Sends the draft now, cancelling the turn under way (D16).
    pub fn send_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_draft(DraftSend::Now, window, cx);
    }

    fn submit_draft(&mut self, send: DraftSend, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_written_comment(cx) && self.store.read(cx).sending_comments() {
            return;
        }
        if self.images.saving() {
            self.images.send_after_saves(send);
            return;
        }
        let text = self.take_draft(window, cx);
        // The comments not sent go with the draft's message, or make a turn of their own (#196).
        let groups = if text.is_some() || self.has_written_comment(cx) {
            self.take_comments(cx)
        } else {
            Vec::new()
        };
        if !groups.is_empty() {
            self.store.update(cx, |store, cx| match send {
                DraftSend::Fork => store.send_comments_to_fork(text, groups, cx),
                DraftSend::Normal => store.send_comments(text, groups, false, cx),
                DraftSend::Now => store.send_comments(text, groups, true, cx),
            });
            self.rendered.invalidate();
            self.render_markdown(window, cx);
            self.paint_highlights(cx);
            return;
        }
        self.store.update(cx, |store, cx| match (send, text) {
            (DraftSend::Normal, Some(text)) => store.send(text, cx),
            (DraftSend::Now, Some(text)) => store.send_now(text, cx),
            (DraftSend::Fork, text) => store.send_to_fork(text, cx),
            _ => {}
        });
    }

    /// Cancels the turn under way.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, _| store.cancel());
    }

    /// ⎋: gives up the edit of an earlier prompt, or else cancels the turn under way. Whether it
    /// had either to cancel; when not, ⎋ is left to the editor, as Vim's in normal mode (#154).
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing.is_some() {
            self.cancel_edit(window, cx);
            true
        } else {
            let running = self.store.read(cx).is_running();
            self.cancel(cx);
            running
        }
    }

    /// Send to Fork (L39): sends the draft to a new fork of the thread, which opens; with an empty
    /// draft, the fork opens with no new message. It does nothing while the person edits an
    /// earlier prompt.
    pub fn send_to_fork(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_menu_open = false;
        if self.editing.is_some() {
            return;
        }
        self.submit_draft(DraftSend::Fork, window, cx);
        cx.notify();
    }

    fn take_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let text = self.draft_text(cx).trim().to_owned();
        if text.is_empty() {
            return None;
        }
        self.set_draft("", window, cx);
        Some(text)
    }

    /// Lays the store's transcript out again and, if it changed, puts it in the history.
    fn sync_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rejected = self.store.update(cx, |store, _| store.take_rejected());
        if !rejected.is_empty() {
            let draft = self.draft_text(cx);
            if !draft.is_empty() {
                rejected.push(draft);
            }
            self.set_draft(&rejected.join("\n\n"), window, cx);
        }
        let store = self.store.read(cx);
        let cards: Vec<RequestCard> = store.requests().iter().map(RequestCard::new).collect();
        let document = Document::with_messages(
            &located_entries(&store.turns()),
            &self.toggled,
            &cards,
            &store.queue(),
        );
        let comments_changed = self.delivered_comments.deliver(store.comment_threads());
        if document == self.document {
            if comments_changed {
                self.rendered.invalidate();
                self.render_markdown(window, cx);
            }
            self.paint_highlights(cx);
            cx.notify();
            return;
        }
        if self.editing.is_some() && !self.keep_edit(&document) {
            self.cancel_edit(window, cx);
            self.store
                .update(cx, |store, cx| store.report(STALE_EDIT, cx));
        }
        self.request_forms.sync(&cards, window, cx);
        let in_draft = self.selection_in_draft(cx);
        let shown = self.parts.shown(self.editing.is_some());
        let old = shown.read(cx).text();
        let text = match &self.editing {
            Some(editing) => after(&document.text, &editing.range).to_owned(),
            None => document.text.clone(),
        };
        shown.update(cx, |history, cx| {
            // The buffer takes the edit from code; only the person's edits are refused.
            if let Some(added) = text.strip_prefix(old.as_str()) {
                history.append(added, cx);
            } else {
                history.set_text(text.as_str(), cx);
            }
        });
        self.document = document;
        self.set_excerpts(cx);
        if let Some(range) = in_draft {
            self.select_in_draft(range, window, cx);
        }
        self.rendered.invalidate();
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        self.editor.update(cx, |editor, cx| {
            editor.request_autoscroll(Autoscroll::newest(), cx);
        });
        cx.notify();
    }

    fn on_editor_event(
        &mut self,
        _: &Entity<Editor>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            event,
            EditorEvent::Edited { .. } | EditorEvent::SelectionsChanged { .. }
        ) {
            self.render_markdown(window, cx);
            self.sync_avatar_caret(window, cx);
            self.sync_picker(window, cx);
            cx.notify();
        } else if matches!(event, EditorEvent::Focused | EditorEvent::Blurred) {
            self.sync_avatar_caret(window, cx);
        } else if matches!(event, EditorEvent::ScrollPositionChanged { .. }) {
            // The rail follows the message at the top of the view.
            cx.notify();
        }
    }

    /// Restyles the transcript from its markdown. The line under the caret shows its markers,
    /// so the person edits the source; every other line shows the rendered form.
    fn render_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.editor.read(cx).buffer().read(cx).snapshot(cx);
        let text = snapshot.text();
        let selections = &self.editor.read(cx).selections;
        let selection = *selections.newest_anchor();
        let caret = selection.head().to_offset(&snapshot).0;
        let selected = selections.count() != 1 || selection.tail().to_offset(&snapshot).0 != caret;
        let line = caret_line(&text, caret);
        if self.rendered.is_current(&text, line, selected) {
            return;
        }
        let draft_start = text.len() - self.parts.draft_len(cx);
        let document = self.shown(cx);
        let plan = preview_document(
            &text,
            caret,
            markdown_sections(&document, draft_start..text.len()),
            draft_start..text.len(),
        );
        let missing = plan
            .images
            .iter()
            .map(|line| image_source(&text[line.clone()]).to_owned())
            .filter(|source| !self.images.contains(source))
            .collect();
        self.load_images(missing, window, cx);
        self.draw(drawing_keys(&text, &plan), window, cx);
        self.note_diagram_at_caret(&text, &plan, (!selected).then_some(caret), draft_start);
        let blocks = self.blocks(&document, &text, &plan, draft_start, cx);
        let old_blocks = std::mem::take(&mut self.blocks);
        let muted = document.muted;
        let diagram_context = DiagramKeyContext(self.drawings.key_context());
        let (blocks, terminals) = self.editor.update(cx, |editor, cx| {
            diagram_context.update(editor);
            apply_preview(editor, &plan, &muted, old_blocks, blocks, window, cx)
        });
        self.blocks = blocks;
        self.terminals.set_blocks(terminals);
        self.rendered.record(text, line, selected);
    }
}

/// The prose and messages of the document, each its own markdown section, and the draft.
fn markdown_sections(document: &Document, draft: Range<usize>) -> Vec<Range<usize>> {
    document
        .markdown
        .iter()
        .cloned()
        .chain(std::iter::once(draft))
        .collect()
}

impl Render for ThreadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut context = KeyContext::default();
        context.add(KEY_CONTEXT);
        let send_context = if self.store.read(cx).subagent_parent().is_some() {
            ""
        } else if self.send_with_modifier {
            SEND_WITH_MODIFIER_CONTEXT
        } else {
            SEND_WITH_ENTER_CONTEXT
        };
        if self.picker_takes_keys(cx) {
            context.add(prefixes::PICKER_CONTEXT);
        }
        let view = Self::with_selector_actions(Self::with_picker_actions(v_flex(), cx), cx);
        let view = Self::with_diagram_actions(Self::with_vim_search_actions(view, cx), cx);
        let view = Self::with_subagent_actions(view, cx);
        let view = Self::with_transcript_tab_navigation(view, cx)
            .key_context(context)
            .on_action(cx.listener(|this, _: &SendMessage, window, cx| this.send(window, cx)))
            .on_action(cx.listener(|this, _: &SendMessageToFork, window, cx| {
                this.send_to_fork(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelGeneration, window, cx| {
                if !this.escape(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenLinkAtCursor, _, cx| this.open_link(cx)))
            .on_action(cx.listener(Self::on_view_comment))
            .on_action(cx.listener(|this, _: &OpenInteractiveShell, _, cx| this.open_terminal(cx)))
            .on_action(cx.listener(|this, _: &AddProject, window, cx| {
                this.toggle_add_project_menu(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddComment, window, cx| {
                this.add_comment(window, cx);
            }))
            .on_action(cx.listener(|this, _: &HighlightSelection, window, cx| {
                this.highlight_selection(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &HighlightSelectionWithNote, window, cx| {
                    this.highlight_selection_with_note(window, cx);
                }),
            )
            .capture_action(cx.listener(Self::select_all))
            .capture_action(cx.listener(Self::undo_cancel_comment))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_paths(paths.paths(), window, cx);
            }))
            .size_full()
            .bg(color(style::CONTENT_BACKGROUND))
            .text_color(color(style::TEXT))
            .font_family(PROSE_FONT)
            .child(
                self.render_transcript_with_rail(cx)
                    .key_context(send_context)
                    .capture_action(cx.listener(Self::paste)),
            )
            .when(self.shows_fork_introduction(cx), |this| {
                this.child(Self::render_fork_introduction(cx))
            })
            .when(self.shows_edit_warning(cx), |this| {
                this.child(Self::render_edit_warning(cx))
            })
            .when_some(self.store.read(cx).usage_limit(), |this, resume_at| {
                this.child(render_usage_limit(resume_at))
            })
            .when_some(
                self.store.read(cx).notice().map(str::to_owned),
                |this, notice| this.child(render_notice(notice)),
            )
            .when_some(
                self.terminals().read(cx).error().map(str::to_owned),
                |this, error| {
                    this.child(
                        div()
                            .debug_selector(|| "terminal-error".to_owned())
                            .px_3()
                            .py_1()
                            .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                    )
                },
            )
            .when_some(
                self.store.read(cx).error().map(str::to_owned),
                |this, error| {
                    this.child(
                        div()
                            .debug_selector(|| "thread-error".to_owned())
                            .px_3()
                            .py_1()
                            .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                    )
                },
            )
            .children(self.render_vim_search(cx))
            .children(self.render_subagent_read_only(cx))
            .child(self.render_bar(cx));
        self.with_overlays(view, cx)
    }
}
