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

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::{any::TypeId, ops::Range, sync::Arc};

use editor::{
    Editor, EditorEvent, EditorMode, FoldPlaceholder, HighlightKey, MultiBuffer, MultiBufferOffset,
    PathKey, SelectionEffects, SizingBehavior, ToOffset as _,
    actions::{Backtab, MoveToEnd, Tab},
    display_map::{
        BlockContext, BlockPlacement, BlockProperties, BlockStyle, Crease, CustomBlockId,
    },
    scroll::Autoscroll,
};
use gpui::{
    Entity, EventEmitter, ExternalPaths, Focusable as _, FontStyle, FontWeight, Global,
    HighlightStyle, Image, KeyContext, StyledText, Subscription, TextStyleRefinement,
    UnderlineStyle, WeakEntity,
};
use language::{Buffer, Capability, Point, language_settings::SoftWrap};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenuHandle};

use crate::attention::{RequestCard, usage_limit_notice};
use crate::composer_settings::{self, ComposerSettings};
use crate::drawing::{self, DrawingKind};
use crate::highlight;
use crate::markdown::{
    Preview, caret_line, checkout_file_url, is_web_link, link_at, preview_document,
};
use crate::request_form::RequestForm;
use crate::style::{self, color};
use crate::terminal::{InlineTerminal, ThreadTerminalsEvent};
use crate::thread_store::{STALE_EDIT, ThreadStore};
use crate::transcript::{Action, ActionKind, Block, Document, OUTPUT_LINES, located_entries};
use crate::{
    AddComment, AddProject, CancelGeneration, HighlightSelection, HighlightSelectionWithNote,
    OpenInteractiveShell, OpenLinkAtCursor, OpenSubagentAsPrimary, SendMessage, SendMessageToFork,
    ViewComment,
};

pub(crate) struct CheckoutFileOpened {
    pub root: PathBuf,
    pub url: url::Url,
}

impl EventEmitter<CheckoutFileOpened> for ThreadView {}

mod attached_projects;
mod comments;
mod composer_bar;
mod drawings;
mod edit_prompt;
mod images;
mod land_menu;
mod model_menu;
mod prefixes;
mod rail;
mod select_all;
mod send_menu;
mod subagents;
mod terminals;
mod thread_menu;
mod vim_search;
mod work_in;
pub use attached_projects::{
    ADD_PROJECT_TO_THREAD, NO_PROJECTS_FOUND, OPEN_GIT_PROJECT, REMOVE_PROJECT, SEARCH_PROJECTS,
};
pub(crate) use comments::comment_text_rows;
pub use comments::{
    COMMENT_CONTEXT, COMMENT_PLACEHOLDER, COMMENT_SENDS_WITH_ENTER, COMMENT_SENDS_WITH_MODIFIER,
    EDIT_COMMENT, TURN_INTO_NOTE, TURN_INTO_NOTE_DESCRIPTION,
};
use comments::{
    CommentCard, PendingComment, commented_style, render_comment_card, render_comments,
};
pub use composer_bar::{
    AUTOMATIC_COMPACTION, BreakdownRow, COMPACT_AT, COMPACT_NOW, COMPACTING, CONTEXT_UNAVAILABLE,
    HIDE_CONTEXT_BREAKDOWN, SOFT_COMPACTION, VIEW_CONTEXT_BREAKDOWN, breakdown_rows, byte_size,
    percent, tokens, trigger_share, usage_description, used_share,
};
use drawings::{DiagramKeyContext, Drawings, ShownDrawing, drawing_keys, render_drawing};
pub use edit_prompt::{EDIT_WARNING, EDIT_WARNING_TITLE};
use edit_prompt::{Editing, after};
pub use images::UNSUPPORTED_IMAGE;
use images::{IMAGE_ROWS, ImageState, ShownImage, THUMBNAIL_ROWS, image_source, render_image};
pub use land_menu::{
    CREATE_MERGE_SKILL, CREATE_MERGE_SKILL_DESCRIPTION, FINDING_MERGE_SKILLS, MERGE, MERGE_CHANGES,
    MERGE_DESCRIPTION, RETRY_FINDING_MERGE_SKILLS, RUNS_MERGE_SKILL, SKILL_DISCOVERY_FAILED,
    SUBMIT_DRAFT_FIRST, WAIT_FOR_RESPONSE, merge_button,
};
pub use model_menu::{
    MODELS_LOADING, NO_MATCHING_MODELS, NO_MODELS, SELECT_MODEL, SELECT_MODEL_OR_AGENT,
};
use prefixes::PickerState;
pub use subagents::{STOP_SUBAGENT, SUBAGENTS, subagent_icon};
use terminals::{
    FOLDED_TERMINAL_BLOCK_ROWS, TERMINAL_BLOCK_ROWS, TerminalBlocks, TranscriptTerminals,
    render_terminal,
};
pub use thread_menu::{HIGHLIGHT_NOTE_CONTEXT, START_REVIEW_DESCRIPTION};
use thread_menu::{PendingNote, ThreadMenu};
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

/// The reference's introduction of a fork (L43): the fork works in its own copy of the checkout.
pub const FORK_INTRODUCTION_TITLE: &str = "This fork is isolated from its parent thread";
pub const FORK_INTRODUCTION: &str = "It starts with an isolated copy of the parent thread";

/// Whether the person dismissed the introduction of a fork. It comes from the setting
/// `thread_layout.fork_introduction_acknowledged` when the first thread opens, and "Dismiss" and
/// "Reset Fork Introduction" keep it there (#142).
#[derive(Default)]
struct ForkIntroductionDismissed(bool);

impl Global for ForkIntroductionDismissed {}

/// Takes whether the introduction of a fork was dismissed from the settings, when the first thread
/// opens; after that, "Dismiss" and "Reset Fork Introduction" change it.
fn remember_fork_introduction(acknowledged: bool, cx: &mut App) {
    if !cx.has_global::<ForkIntroductionDismissed>() {
        cx.set_global(ForkIntroductionDismissed(acknowledged));
    }
}

/// Shows or hides the introduction of a fork in every view, and keeps it in the settings file.
pub fn set_fork_introduction(settings_file: &std::path::Path, dismissed: bool, cx: &mut App) {
    cx.set_global(ForkIntroductionDismissed(dismissed));
    composer_settings::set_fork_introduction_acknowledged(settings_file, dismissed);
    cx.refresh_windows();
}

/// The excerpts of the document, in order: the transcript (before an edited prompt), the edited
/// prompt, the transcript after it and the draft.
const HISTORY: u64 = 0;
const EDITED: u64 = 1;
const TAIL: u64 = 2;
const DRAFT: u64 = 3;

/// The key context of the view, with the mode of the send keys the bindings pick from.
pub const KEY_CONTEXT: &str = "ThreadView";
pub const SEND_WITH_MODIFIER_CONTEXT: &str = "SendMessageWithModifier";
pub const SEND_WITH_ENTER_CONTEXT: &str = "SendMessageWithEnter";

pub struct ThreadView {
    store: Entity<ThreadStore>,
    editor: Entity<Editor>,
    multibuffer: Entity<MultiBuffer>,
    /// The transcript, or its part before an edited prompt.
    history: Entity<Buffer>,
    /// The earlier prompt the person edits, and the transcript after it.
    edited: Entity<Buffer>,
    tail: Entity<Buffer>,
    draft: Entity<Buffer>,
    /// The transcript as the store gives it now.
    document: Document,
    editing: Option<Editing>,
    /// The folds the person opened or closed, by key.
    toggled: HashMap<String, bool>,
    request_forms: HashMap<u64, Entity<RequestForm>>,
    /// The images of the draft and the transcript.
    images: ImageState,
    /// The Mermaid diagrams and the formulas of the document (#148), drawn or being drawn.
    drawings: Drawings,
    paste_attachment_chars: usize,
    blocks: Vec<CustomBlockId>,
    /// The text, the caret line and whether text was selected at the last markdown pass, so a
    /// pass runs only on a change.
    rendered: Option<(String, usize, bool)>,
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
    /// The comment the person writes on an excerpt of the transcript (#177).
    pending_comment: Option<PendingComment>,
    delivered_comments: DeliveredComments,
    /// The bottom bar's list of the thread's subagents (#169).
    subagents_menu: subagents::SubagentsMenu,
    /// The rail's dash under the mouse, whose card shows (#171), and the ⌥-scroll not yet spent
    /// on a jump, in lines.
    rail_hover: Option<usize>,
    marker_scroll: f32,
    /// The last jump's marker and actual scroll top, when the last message is still visible.
    rail_jump: Option<(usize, f64)>,
    /// Who sends the thread's messages, as the card of the rail names them.
    person: SharedString,
    /// Whether the mentions list the people, which needs an account (L14, #173).
    mention_users: bool,
    _subscriptions: Vec<Subscription>,
}

#[derive(Default)]
struct DeliveredComments {
    threads: Arc<[trama_core::CommentThread]>,
    hidden: HashSet<String>,
    last_viewed: Option<String>,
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
        let read_only = |cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut buffer = Buffer::local("", cx);
                buffer.set_capability(Capability::ReadOnly, cx);
                buffer
            })
        };
        let history = read_only(cx);
        let tail = read_only(cx);
        let edited = cx.new(|cx| Buffer::local("", cx));
        let draft = if store.read(cx).subagent_parent().is_some() {
            read_only(cx)
        } else {
            cx.new(|cx| Buffer::local("", cx))
        };
        let multibuffer = cx.new(|_| MultiBuffer::without_headers(Capability::ReadWrite));
        let editor = cx.new(|cx| transcript_editor(multibuffer.clone(), window, cx));
        // The parts of the document join with no boundary between them, as one document.
        for buffer in [&history, &edited, &tail, &draft] {
            let id = buffer.read(cx).remote_id();
            editor.update(cx, |editor, cx| editor.disable_header_for_buffer(id, cx));
        }
        let terminals = store.read(cx).terminals().clone();
        let subscriptions = vec![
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
            cx.on_release_in(window, |this, window, cx| {
                for image in this.drawings.release_all() {
                    cx.drop_image(image, Some(window));
                }
            }),
            Self::intercept_edits(cx),
        ];
        let composer = ComposerSettings::load(&settings_file);
        remember_fork_introduction(composer.fork_introduction_acknowledged, cx);
        let mut this = Self {
            store,
            editor,
            multibuffer,
            history,
            edited,
            tail,
            draft,
            document: Document::default(),
            editing: None,
            toggled: HashMap::new(),
            request_forms: HashMap::new(),
            images: ImageState::new(composer.image_display),
            drawings: Drawings::default(),
            paste_attachment_chars: composer.paste_attachment_chars,
            blocks: Vec::new(),
            rendered: None,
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
            pending_comment: None,
            delivered_comments: DeliveredComments::default(),
            subagents_menu: subagents::SubagentsMenu::default(),
            rail_hover: None,
            marker_scroll: 0.,
            rail_jump: None,
            person: crate::account::FALLBACK_NAME.into(),
            mention_users: false,
            _subscriptions: subscriptions,
        };
        this.sync_terminals(window, cx);
        this.set_thread_menu(cx);
        this.set_excerpts(cx);
        this.sync_history(window, cx);
        this.editor
            .update(cx, |editor, cx| editor.move_to_end(&MoveToEnd, window, cx));
        window.focus(&this.editor.focus_handle(cx), cx);
        this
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
        self.draft.read(cx).text()
    }

    /// Replaces the draft, as if the person typed it, with the caret at its end.
    pub fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.update(cx, |draft, cx| {
            draft.set_text(text, cx);
        });
        self.set_excerpts(cx);
        self.editor
            .update(cx, |editor, cx| editor.move_to_end(&MoveToEnd, window, cx));
        self.rendered = None;
        self.render_markdown(window, cx);
    }

    /// The whole transcript: the old messages and the draft, as one document.
    pub fn transcript_text(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx)
    }

    /// The read-only part of the transcript as the view shows it.
    pub const fn document(&self) -> &Document {
        &self.document
    }

    /// The send button is enabled when the draft, or the prompt the person edits, has content.
    pub fn can_send(&self, cx: &App) -> bool {
        let text = if self.editing.is_some() {
            self.edited.read(cx).text()
        } else {
            self.draft_text(cx)
        };
        !text.trim().is_empty()
    }

    /// Puts the caret at the offset of the transcript, as a click there does.
    pub fn move_caret_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = MultiBufferOffset(offset);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at..at]);
            });
        });
    }

    /// Whether the view shows the introduction of a fork: the thread is a fork, and the person
    /// has not dismissed it.
    pub fn shows_fork_introduction(&self, cx: &App) -> bool {
        self.store.read(cx).fork_parent().is_some()
            && !cx
                .try_global::<ForkIntroductionDismissed>()
                .is_some_and(|dismissed| dismissed.0)
    }

    /// Hides the introduction of a fork in every fork, for good, as "Dismiss" (#142).
    pub fn dismiss_fork_introduction(&mut self, cx: &mut Context<Self>) {
        set_fork_introduction(&self.settings_file, true, cx);
        cx.notify();
    }

    fn selection_offsets(&self, cx: &App) -> Vec<Range<MultiBufferOffset>> {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        editor
            .selections
            .disjoint_anchors()
            .iter()
            .map(|selection| {
                let (start, end) = (
                    selection.start.to_offset(&snapshot),
                    selection.end.to_offset(&snapshot),
                );
                start.min(end)..start.max(end)
            })
            .collect()
    }

    /// Moves the focus to the composer, as a click on it does.
    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// Whether the caret is at the start of a line of the draft, with nothing selected: where
    /// a `!` opens a shell, as the reference's `OpenInteractiveShellAtLineStart`.
    fn caret_at_draft_line_start(&self, cx: &App) -> bool {
        let selections = self.selection_offsets(cx);
        let [selection] = selections.as_slice() else {
            return false;
        };
        if selection.start != selection.end {
            return false;
        }
        let Some(offset) = self.caret_in_draft(cx) else {
            return false;
        };
        let draft = self.draft_text(cx);
        draft
            .get(..offset)
            .is_some_and(|before| before.is_empty() || before.ends_with('\n'))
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
        self.rendered = None;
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
        if self.images.saving() {
            self.images.send_after_saves(send);
            return;
        }
        let text = self.take_draft(window, cx);
        // A comment being written goes with the draft's message (#177).
        if let Some(group) = self.take_comment(cx) {
            self.store.update(cx, |store, cx| match send {
                DraftSend::Fork => store.send_comments_to_fork(text, vec![group], cx),
                DraftSend::Normal => store.send_comments(text, vec![group], false, cx),
                DraftSend::Now => store.send_comments(text, vec![group], true, cx),
            });
            self.rendered = None;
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

    /// Answers the request of the card with the choice, and opens the page a question asks for.
    pub fn answer(&mut self, key: u64, choice: &str, cx: &mut Context<Self>) {
        let page = self
            .store
            .update(cx, |store, cx| store.answer(key, choice, None, cx));
        if let Some(page) = page {
            if let Some(receipt) = page.receipt {
                cx.spawn(async move |_, cx| {
                    if receipt.accepted().await {
                        cx.update(|cx| cx.open_url(&page.url));
                    }
                })
                .detach();
            } else {
                cx.open_url(&page.url);
            }
        }
    }

    fn submit_request(&self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.request_forms.get(&key) else {
            return;
        };
        if let Some(values) = form.update(cx, |form, cx| form.values(window, cx)) {
            self.store.update(cx, |store, cx| {
                store.answer(key, "submit", Some(values), cx);
            });
        }
    }

    /// Cancels the turn under way.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.store.read(cx).cancel();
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

    fn set_excerpts(&self, cx: &mut Context<Self>) {
        let mut buffers = Vec::new();
        let mut removed = Vec::new();
        let mut part = |order: u64, buffer: &Entity<Buffer>, shown: bool| {
            if shown {
                buffers.push((order, buffer.clone()));
            } else {
                removed.push(PathKey::sorted(order));
            }
        };
        let editing = self.editing.is_some();
        // A thread without messages holds only the draft, so the caret has nowhere else to go.
        part(
            HISTORY,
            &self.history,
            !self.history.read(cx).text().is_empty(),
        );
        part(EDITED, &self.edited, editing);
        part(
            TAIL,
            &self.tail,
            editing && !self.tail.read(cx).text().is_empty(),
        );
        part(DRAFT, &self.draft, true);
        self.multibuffer.update(cx, |multibuffer, cx| {
            multibuffer.remove_excerpts_for_paths(removed, cx);
            for (order, buffer) in buffers {
                let end = buffer.read(cx).max_point();
                multibuffer.set_excerpts_for_path(
                    PathKey::sorted(order),
                    buffer,
                    [Point::zero()..end],
                    0,
                    cx,
                );
            }
        });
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
        let comments = store.comment_threads();
        let comments_changed = !Arc::ptr_eq(&self.delivered_comments.threads, comments);
        if comments_changed {
            self.delivered_comments.threads = Arc::clone(comments);
        }
        if document == self.document {
            if comments_changed {
                self.rendered = None;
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
        self.request_forms
            .retain(|key, _| cards.iter().any(|card| card.key == *key));
        for card in &cards {
            if let Some(fields) = &card.form {
                self.request_forms
                    .entry(card.key)
                    .or_insert_with(|| cx.new(|cx| RequestForm::new(fields, window, cx)));
            }
        }
        let in_draft = self.selection_in_draft(cx);
        let shown = if self.editing.is_some() {
            &self.tail
        } else {
            &self.history
        };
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
        self.rendered = None;
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        self.editor.update(cx, |editor, cx| {
            editor.request_autoscroll(Autoscroll::newest(), cx);
        });
        cx.notify();
    }

    /// Where the caret sits in the draft, if it is there.
    fn caret_in_draft(&self, cx: &App) -> Option<usize> {
        let snapshot = self.editor.read(cx).buffer().read(cx).snapshot(cx);
        let caret = self
            .editor
            .read(cx)
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let draft_start = snapshot.len().0 - self.draft.read(cx).len();
        caret.checked_sub(draft_start)
    }

    fn caret_in_read_only_excerpt(&self, window: &Window, cx: &App) -> bool {
        if !self.editor.focus_handle(cx).is_focused(window) {
            return false;
        }
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        snapshot
            .anchor_to_buffer_anchor(editor.selections.newest_anchor().head())
            .is_some_and(|(_, buffer)| !buffer.capability.editable())
    }

    fn with_transcript_tab_navigation(element: Div, cx: &Context<Self>) -> Div {
        element
            .capture_action(cx.listener(|this, _: &Tab, window, cx| {
                if this.caret_in_read_only_excerpt(window, cx) {
                    cx.stop_propagation();
                    window.focus_next(cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Backtab, window, cx| {
                if this.caret_in_read_only_excerpt(window, cx) {
                    cx.stop_propagation();
                    window.focus_prev(cx);
                }
            }))
    }

    /// The selection's endpoints relative to the draft, in the order it was made.
    fn selection_in_draft(&self, cx: &App) -> Option<Range<usize>> {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let draft_start = snapshot.len().0 - self.draft.read(cx).len();
        let selection = editor.selections.newest_anchor();
        let start = selection
            .tail()
            .to_offset(&snapshot)
            .0
            .checked_sub(draft_start)?;
        let end = selection
            .head()
            .to_offset(&snapshot)
            .0
            .checked_sub(draft_start)?;
        Some(start..end)
    }

    fn put_caret_in_draft(&self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.select_in_draft(offset..offset, window, cx);
    }

    /// Restores the selection after the transcript above the draft changes.
    fn select_in_draft(&self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft.read(cx).len();
        self.editor.update(cx, |editor, cx| {
            let start = editor.buffer().read(cx).snapshot(cx).len().0 - draft;
            let at = |offset: usize| MultiBufferOffset(start + offset.min(draft));
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at(range.start)..at(range.end)]);
            });
        });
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
            self.sync_picker(window, cx);
            cx.notify();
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
        if self
            .rendered
            .as_ref()
            .is_some_and(|(last, previous_line, was_selected)| {
                *last == text && *previous_line == line && *was_selected == selected
            })
        {
            return;
        }
        let draft_start = text.len() - self.draft.read(cx).len();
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
        self.rendered = Some((text, line, selected));
    }

    fn open_link(&self, cx: &mut Context<Self>) {
        if !self.open_link_at_caret(cx) {
            cx.propagate();
        }
    }

    fn open_link_at_caret(&self, cx: &mut Context<Self>) -> bool {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let caret = editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let text = snapshot.text();
        let draft_start = text.len() - self.draft.read(cx).len();
        let target = markdown_sections(&self.shown(cx), draft_start..text.len())
            .into_iter()
            .find(|section| section.contains(&caret))
            .and_then(|section| {
                let offset = caret - section.start;
                link_at(&text[section], offset)
            });
        target.is_some_and(|target| {
            self.open_link_target(target, cx);
            true
        })
    }

    fn open_link_target(&self, target: &str, cx: &mut Context<Self>) {
        if is_web_link(target) {
            cx.open_url(target);
        } else if let Some(place) = self.store.read(cx).place()
            && let Some(url) = checkout_file_url(&place.root, target)
        {
            cx.open_url(url.as_str());
            cx.emit(CheckoutFileOpened {
                root: place.root.clone(),
                url,
            });
        }
    }

    /// The blocks above the draft: the inline terminals, the blank row under the messages and the
    /// person's avatar beside the draft's first line.
    fn draft_blocks(
        &self,
        draft_start: usize,
        cx: &Context<Self>,
    ) -> Vec<(Range<usize>, BlockKind)> {
        let draft = draft_start..draft_start;
        let mut blocks = Vec::new();
        // A blank row parts the draft from the messages above it, as a blank line parts them.
        if draft_start > 0 {
            blocks.push((draft.clone(), BlockKind::Gap));
        }
        // The composer of a subagent's thread is closed (#169): no one writes there.
        let avatar = self.store.read(cx).subagent_parent().is_none();
        // The inline terminals open where the draft is, as the reference's (#174): the first one
        // takes the person's avatar beside its header, and the draft follows them.
        let terminals = self.terminals().read(cx).inline(cx);
        if terminals.is_empty() && avatar {
            blocks.push((draft.clone(), BlockKind::Avatar));
        }
        blocks.extend(terminals.into_iter().enumerate().map(|(index, terminal)| {
            let folded = terminal.read(cx).folded();
            (
                draft.clone(),
                BlockKind::Terminal {
                    terminal,
                    avatar: avatar && index == 0,
                    folded,
                },
            )
        }));
        blocks
    }

    fn blocks(
        &self,
        document: &Document,
        text: &str,
        plan: &Preview,
        draft_start: usize,
        cx: &Context<Self>,
    ) -> Vec<(Range<usize>, BlockKind)> {
        let view = cx.entity().downgrade();
        let mut blocks = self.draft_blocks(draft_start, cx);
        for placed in &document.blocks {
            let form = match &placed.block {
                Block::Request(card) => self.request_forms.get(&card.key).cloned(),
                _ => None,
            };
            blocks.push((
                placed.line.clone(),
                BlockKind::Transcript(placed.block.clone(), view.clone(), form),
            ));
        }
        for (range, card) in self.comment_cards(cx) {
            blocks.push((range, BlockKind::Comment(card)));
        }
        for heading in &plan.headings {
            let title = SharedString::from(text[heading.text.clone()].to_string());
            blocks.push((
                heading.line.clone(),
                BlockKind::Heading(title, heading.level),
            ));
        }
        let thumbnail = self.images.thumbnails();
        let mut occurrences = HashMap::new();
        for line in &plan.images {
            let source = image_source(&text[line.clone()]);
            let occurrence = occurrences.entry(source).or_insert(0);
            blocks.push((
                line.clone(),
                BlockKind::Image {
                    image: self.images.get(source),
                    folded: self.images.folded(source, *occurrence),
                    thumbnail,
                    source: source.into(),
                    occurrence: *occurrence,
                    view: view.clone(),
                },
            ));
            *occurrence += 1;
        }
        for (line, label) in &plan.attachments {
            let label = SharedString::from(text[label.clone()].to_owned());
            blocks.push((line.clone(), BlockKind::Attachment(label)));
        }
        let syntax = cx.theme().syntax().clone();
        let mut drawn = HashMap::new();
        let mut diagram_occurrences = HashMap::new();
        let mut code_blocks = 0;
        let mut code = |code: String, highlights| {
            code_blocks += 1;
            BlockKind::Code {
                code,
                highlights,
                occurrence: code_blocks - 1,
            }
        };
        for block in &plan.code_blocks {
            let source = text[block.code.clone()].to_owned();
            let highlights = highlight::highlights(&source, &block.language, &syntax);
            let kind = if drawing::is_mermaid(&block.language) {
                let occurrence = diagram_occurrences
                    .entry(&text[block.code.clone()])
                    .or_insert(0);
                let kind = self.drawn_block(
                    DrawingKind::Mermaid,
                    &source,
                    &highlights,
                    &mut drawn,
                    *occurrence,
                    cx,
                );
                *occurrence += 1;
                kind
            } else {
                None
            };
            blocks.push((
                block.lines.clone(),
                kind.unwrap_or_else(|| code(source, highlights)),
            ));
        }
        for formula in &plan.formulas {
            let latex = text[formula.formula.clone()].to_owned();
            let kind = self.drawn_block(DrawingKind::Math, &latex, &[], &mut drawn, 0, cx);
            blocks.push((
                formula.lines.clone(),
                kind.unwrap_or_else(|| code(latex, Vec::new())),
            ));
        }
        for table in &plan.tables {
            blocks.push((table.lines.clone(), BlockKind::Table(table.rows.clone())));
        }
        blocks
    }

    fn render_fork_introduction(cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .debug_selector(|| "fork-introduction".to_owned())
            .mx_3()
            .mb_1()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_start()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .bg(color(style::ELEMENT_BACKGROUND))
            .child(
                div().pt_0p5().child(
                    Icon::new(IconName::GitBranch)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(Label::new(FORK_INTRODUCTION_TITLE).size(LabelSize::Small))
                    .child(
                        Label::new(FORK_INTRODUCTION)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "dismiss-subthread-introduction".to_owned())
                    .child(
                        Button::new("dismiss-subthread-introduction", "Dismiss")
                            .size(ButtonSize::Compact)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.dismiss_fork_introduction(cx)),
                            ),
                    ),
            )
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let muted = |name| Icon::new(name).size(IconSize::Small).color(Color::Muted);
        let place = store.place().cloned();
        let running = store.is_running();
        let can_send = self.can_send(cx);
        h_flex()
            .h(px(36.))
            .flex_none()
            .px_3()
            .justify_between()
            .border_t_1()
            .border_color(color(style::BORDER))
            .child(
                h_flex()
                    .gap_1p5()
                    // A thread without a project (#155) has no checkout nor branch to show.
                    .when_some(
                        place.and_then(|place| Some((place.project?, place.branch))),
                        |this, (project, branch)| {
                            this.child(
                                self.render_checkout_chip(checkout_chip(project, branch), cx),
                            )
                        },
                    )
                    .children(self.render_attached_projects(cx))
                    // "Add Project to Thread" (#150) also applies to a thread without a project.
                    .child(self.render_add_project_button()),
            )
            .child(
                h_flex()
                    .gap_2p5()
                    .child(self.render_subagents_button(cx))
                    .child(self.render_terminals_button(cx))
                    .child(self.render_context_ring(cx))
                    .child(muted(IconName::Chat))
                    .child(self.render_model_selector(cx))
                    .when(running && can_send, |this| {
                        this.child(
                            div().debug_selector(|| "send-now".to_owned()).child(
                                Button::new("send-now", "Send Now")
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_now(window, cx);
                                    })),
                            ),
                        )
                    })
                    .child(self.render_send_button(running, can_send, cx)),
            )
    }
}

/// The chip of the checkout in the bar: the project and, in git, the branch.
fn checkout_chip(project: String, branch: Option<String>) -> impl IntoElement {
    let selector = project.clone();
    h_flex()
        .debug_selector(|| "bar-checkout".to_owned())
        .gap_1p5()
        .child(
            Icon::new(IconName::Folder)
                .size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(
            div()
                .debug_selector(move || format!("bar-project-{selector}"))
                .child(Label::new(project).size(LabelSize::Small)),
        )
        .when_some(branch, |this, branch| {
            let selector = branch.clone();
            this.child(Label::new("/").size(LabelSize::Small).color(Color::Muted))
                .child(
                    div()
                        .debug_selector(move || format!("bar-branch-{selector}"))
                        .child(
                            Label::new(branch)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
        })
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

enum BlockKind {
    /// The person's avatar beside the draft.
    Avatar,
    /// The blank row between the messages and the draft.
    Gap,
    Heading(SharedString, u8),
    Image {
        image: Option<Arc<Image>>,
        folded: bool,
        /// A small preview in place of the image at the column's width.
        thumbnail: bool,
        source: SharedString,
        occurrence: usize,
        view: WeakEntity<ThreadView>,
    },
    /// A text the person attached, as a chip with its name and size.
    Attachment(SharedString),
    Code {
        code: String,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        /// Which code block of the document it is, for its selector.
        occurrence: usize,
    },
    Table(Vec<Vec<String>>),
    /// A drawn Mermaid diagram or formula (#148).
    Drawing(ShownDrawing),
    Transcript(Block, WeakEntity<ThreadView>, Option<Entity<RequestForm>>),
    /// The card of a comment (#177), under the line where its excerpt ends.
    Comment(CommentCard),
    /// An inline terminal of the thread (#146), with the person's avatar beside its header when
    /// it is the first one, in place of the draft (#174); a folded one shows its header alone.
    Terminal {
        terminal: Entity<InlineTerminal>,
        avatar: bool,
        folded: bool,
    },
}

impl BlockKind {
    /// The avatar comes after the other blocks above its line, so it draws on that line.
    const fn priority(&self) -> usize {
        match self {
            Self::Avatar | Self::Transcript(Block::Avatar, ..) => 1,
            _ => 0,
        }
    }
}

fn transcript_editor(
    multibuffer: Entity<MultiBuffer>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> Editor {
    let mode = EditorMode::Full {
        scale_ui_elements_with_buffer_font_size: false,
        show_active_line_background: false,
        sizing_behavior: SizingBehavior::Default,
    };
    let mut editor = Editor::new(mode, multibuffer, None, window, cx);
    editor.register_addon(DiagramKeyContext::default());
    // Vim takes the composer when Vim mode is on (#154), as in Zed's agent composer.
    editor.set_use_modal_editing(true);
    // The gutter is the column of the avatars, as the reference's: the text of every message
    // starts right of it, and only the avatars are drawn in it.
    editor.set_show_gutter(true, cx);
    editor.set_show_line_numbers(false, cx);
    editor.set_show_git_diff_gutter(false, cx);
    editor.set_show_code_actions(false, cx);
    editor.set_show_runnables(false, cx);
    editor.set_show_breakpoints(false, cx);
    editor.set_show_bookmarks(false, cx);
    editor.set_show_indent_guides(false, cx);
    editor.set_show_wrap_guides(false, cx);
    editor.set_show_vertical_scrollbar(false, cx);
    editor.disable_expand_excerpt_buttons(cx);
    editor.set_soft_wrap_mode(SoftWrap::EditorWidth, cx);
    editor.set_text_style_refinement(TextStyleRefinement {
        font_family: Some(PROSE_FONT.into()),
        font_size: Some(px(PROSE_FONT_SIZE).into()),
        line_height: Some(relative(1.4)),
        color: Some(color(style::TEXT)),
        ..TextStyleRefinement::default()
    });
    editor
}

fn apply_preview(
    editor: &mut Editor,
    plan: &Preview,
    muted: &[Range<usize>],
    old_blocks: Vec<CustomBlockId>,
    blocks: Vec<(Range<usize>, BlockKind)>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> (Vec<CustomBlockId>, TerminalBlocks) {
    let snapshot = editor.buffer().read(cx).snapshot(cx);
    let anchors = |range: &Range<usize>| {
        snapshot.anchor_after(MultiBufferOffset(range.start))
            ..snapshot.anchor_before(MultiBufferOffset(range.end))
    };
    editor.remove_folds_with_type(
        &[MultiBufferOffset(0)..snapshot.len()],
        TypeId::of::<MarkdownFold>(),
        false,
        cx,
    );
    editor.remove_blocks(old_blocks.into_iter().collect(), None, cx);
    for (key, ranges, style) in [
        (STRONG, plan.strong.as_slice(), bold()),
        (EMPHASIS, plan.emphasis.as_slice(), italic()),
        (CODE, plan.code.as_slice(), code()),
        (RAW_HEADING, plan.raw_headings.as_slice(), bold()),
        (LINK, plan.links.as_slice(), link()),
        (MUTED, muted, muted_style()),
    ] {
        editor.clear_highlights(key, cx);
        if !ranges.is_empty() {
            editor.highlight_text(key, ranges.iter().map(&anchors).collect(), style, cx);
        }
    }
    let creases = plan
        .hidden
        .iter()
        .map(|range| (range, hidden_placeholder()))
        .chain(
            plan.bullets
                .iter()
                .map(|range| (range, bullet_placeholder())),
        )
        .map(|(range, placeholder)| {
            Crease::simple(
                MultiBufferOffset(range.start)..MultiBufferOffset(range.end),
                placeholder,
            )
        })
        .collect();
    editor.fold_creases(creases, false, window, cx);
    let (properties, terminals): (Vec<_>, Vec<_>) = layout_blocks(blocks, anchors, cx).unzip();
    let ids = editor.insert_blocks(properties, None, cx);
    let terminals = ids
        .iter()
        .copied()
        .zip(terminals)
        .flat_map(|(block, terminals)| {
            terminals
                .into_iter()
                .map(move |(id, row)| (id, (block, row)))
        })
        .collect();
    (ids, terminals)
}

type AnchoredBlock = BlockProperties<editor::Anchor>;
type TerminalId = trama_runtime::TerminalId;

fn layout_blocks(
    blocks: Vec<(Range<usize>, BlockKind)>,
    anchors: impl Fn(&Range<usize>) -> Range<editor::Anchor>,
    cx: &App,
) -> impl Iterator<Item = (AnchoredBlock, Vec<(TerminalId, u32)>)> {
    let mut above: HashMap<_, Vec<_>> = HashMap::new();
    let mut layout = Vec::new();
    // The callers emit the blocks above each line before the one that replaces it.
    for (range, kind) in blocks {
        let terminal = match &kind {
            BlockKind::Terminal { terminal, .. } => Some(terminal.read(cx).id()),
            _ => None,
        };
        if let BlockKind::Comment(card) = kind {
            let end = anchors(&range).end;
            layout.push((comment_block(end, card, cx), Vec::new()));
            continue;
        }
        let block = block_properties(anchors(&range), kind);
        if range.is_empty() {
            above
                .entry(range.start)
                .or_default()
                .push((block, terminal));
        } else if let Some(prefix) = above.remove(&range.start) {
            layout.push(stack_with_replacement(block, prefix));
        } else {
            layout.push((block, Vec::new()));
        }
    }
    layout.into_iter().chain(
        above
            .into_values()
            .flatten()
            .map(|(block, terminal)| (block, terminal.map(|id| (id, 0)).into_iter().collect())),
    )
}

/// The editor discards `Above` blocks on replaced rows. Draw them with the replacement instead.
fn stack_with_replacement(
    mut body: AnchoredBlock,
    prefix: Vec<(AnchoredBlock, Option<TerminalId>)>,
) -> (AnchoredBlock, Vec<(TerminalId, u32)>) {
    let mut renderers = Vec::new();
    let mut terminals = Vec::new();
    let mut rows = 0;
    for (block, terminal) in prefix {
        let height = block.height.unwrap_or_default();
        if let Some(id) = terminal {
            terminals.push((id, rows));
        }
        renderers.push((height, block.render));
        rows += height;
    }
    let body_rows = body.height.unwrap_or_default();
    renderers.push((body_rows, body.render));
    body.height = Some(rows + body_rows);
    body.render = Arc::new(move |cx: &mut BlockContext| {
        v_flex()
            .w_full()
            .children(renderers.iter().map(|(height, render)| {
                let height = Pixels::from(f64::from(cx.line_height) * f64::from(*height));
                div().w_full().h(height).flex_none().child(render(cx))
            }))
            .into_any_element()
    });
    (body, terminals)
}

/// The card of a comment, under the line where its excerpt ends.
fn comment_block(end: editor::Anchor, card: CommentCard, cx: &App) -> AnchoredBlock {
    BlockProperties {
        placement: BlockPlacement::Below(end),
        height: Some(card.rows(cx)),
        style: BlockStyle::Fixed,
        render: Arc::new(move |cx: &mut BlockContext| render_comment_card(&card, cx)),
        priority: 0,
    }
}

fn block_properties(
    range: Range<editor::Anchor>,
    kind: BlockKind,
) -> BlockProperties<editor::Anchor> {
    let replace = BlockPlacement::Replace(range.start..=range.end);
    let priority = kind.priority();
    let (placement, height, render): (_, _, editor::display_map::RenderBlock) = match kind {
        BlockKind::Avatar => (
            BlockPlacement::Above(range.start),
            Block::Avatar.rows(),
            Arc::new(|cx: &mut BlockContext| render_avatar("composer-avatar", cx)),
        ),
        BlockKind::Gap => (
            BlockPlacement::Above(range.start),
            1,
            Arc::new(|_: &mut BlockContext| div().into_any_element()),
        ),
        BlockKind::Heading(title, level) => (
            replace,
            HEADING_ROWS,
            Arc::new(move |cx: &mut BlockContext| render_heading(&title, level, cx)),
        ),
        BlockKind::Image {
            image,
            folded,
            thumbnail,
            source,
            occurrence,
            view,
        } => {
            let rows = image_rows(folded || image.is_none(), thumbnail);
            let shown = ShownImage {
                image,
                folded,
                rows,
                source,
                occurrence,
            };
            (
                replace,
                1 + u32::from(rows),
                Arc::new(move |cx: &mut BlockContext| render_image(&shown, &view, cx)),
            )
        }
        BlockKind::Attachment(label) => (
            replace,
            1,
            Arc::new(move |cx: &mut BlockContext| render_attachment(&label, cx)),
        ),
        BlockKind::Code {
            code,
            highlights,
            occurrence,
        } => (
            replace,
            u32::try_from(code.lines().count()).unwrap_or(0) + 1,
            Arc::new(move |cx: &mut BlockContext| render_code(&code, &highlights, occurrence, cx)),
        ),
        BlockKind::Table(rows) => (
            replace,
            u32::try_from(rows.len()).unwrap_or(0) + 1,
            Arc::new(move |cx: &mut BlockContext| render_table(&rows, cx)),
        ),
        BlockKind::Drawing(shown) => (
            replace,
            1, // The editor measures the drawing and rounds its height to whole rows.
            Arc::new(move |cx: &mut BlockContext| render_drawing(&shown, cx)),
        ),
        BlockKind::Terminal {
            terminal,
            avatar,
            folded,
        } => (
            BlockPlacement::Above(range.start),
            if folded {
                FOLDED_TERMINAL_BLOCK_ROWS
            } else {
                TERMINAL_BLOCK_ROWS
            },
            terminal_block(terminal, avatar),
        ),
        BlockKind::Comment(_) => unreachable!("a comment's card is laid out apart"),
        BlockKind::Transcript(block, view, form) => (
            if block.replaces() {
                replace
            } else {
                BlockPlacement::Above(range.start)
            },
            block.rows(),
            Arc::new(move |cx: &mut BlockContext| {
                render_transcript_block(&block, &view, form.as_ref(), cx)
            }),
        ),
    };
    BlockProperties {
        placement,
        // A block of no rows, as the avatar, draws over the line it sits above.
        height: (height > 0).then_some(height),
        style: BlockStyle::Fixed,
        render,
        priority,
    }
}

/// Draws an inline terminal's block, with the person's avatar in the gutter when asked.
fn terminal_block(
    terminal: Entity<InlineTerminal>,
    avatar: bool,
) -> editor::display_map::RenderBlock {
    Arc::new(move |cx: &mut BlockContext| {
        let avatar = avatar.then(|| {
            let left = (cx.margins.gutter.full_width() - AVATAR_SIZE - AVATAR_GAP).max(px(0.));
            avatar_circle("composer-avatar").left(left)
        });
        render_terminal(&terminal, avatar, cx)
    })
}

/// The rows of an image under its label: none when it is folded or not loaded yet.
const fn image_rows(hidden: bool, thumbnail: bool) -> u8 {
    match (hidden, thumbnail) {
        (true, _) => 0,
        (false, true) => THUMBNAIL_ROWS,
        (false, false) => IMAGE_ROWS,
    }
}

/// The person's avatar, in the gutter left of the line below it and centered on that line.
fn render_avatar(selector: &'static str, cx: &mut BlockContext) -> AnyElement {
    let left = (cx.margins.gutter.full_width() - AVATAR_SIZE - AVATAR_GAP).max(px(0.));
    div()
        .relative()
        .child(
            avatar_circle(selector)
                .left(left)
                .top((cx.line_height - AVATAR_SIZE) / 2.),
        )
        .into_any_element()
}

/// The person's avatar, placed absolutely by its caller.
fn avatar_circle(selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .absolute()
        .size(AVATAR_SIZE)
        .rounded_full()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.))
        .text_color(color(style::TEXT_MUTED))
        .child(
            Icon::new(IconName::Person)
                .size(IconSize::XSmall)
                .color(Color::Muted),
        )
}

fn render_heading(title: &SharedString, level: u8, cx: &mut BlockContext) -> AnyElement {
    let size = match level {
        1 => 24.0,
        2 => 20.0,
        _ => 17.0,
    };
    div()
        .debug_selector(|| "heading".into())
        .pl(cx.margins.gutter.full_width())
        .h_full()
        .flex()
        .items_center()
        .font_family(PROSE_FONT)
        .text_size(px(size))
        .font_weight(FontWeight::BOLD)
        .text_color(color(style::TEXT))
        .child(title.clone())
        .into_any_element()
}

/// A notice of the turn for the person, such as images its model did not read.
/// The notice of a turn that waits for the usage limit, with when it resumes.
fn render_usage_limit(resume_at: trama_core::Timestamp) -> impl IntoElement {
    let at = crate::attention::time_of_day(resume_at);
    h_flex()
        .debug_selector(move || format!("thread-usage-limit-{at}"))
        .px_3()
        .py_1()
        .gap_1p5()
        .child(
            Icon::new(IconName::Clock)
                .size(IconSize::XSmall)
                .color(Color::Warning),
        )
        .child(
            Label::new(usage_limit_notice(resume_at))
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
}

fn render_notice(notice: String) -> impl IntoElement {
    h_flex()
        .debug_selector(|| "thread-notice".to_owned())
        .px_3()
        .py_1()
        .gap_1p5()
        .child(
            Icon::new(IconName::Warning)
                .size(IconSize::XSmall)
                .color(Color::Warning),
        )
        .child(
            Label::new(notice)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
}

/// A text the person attached: a chip with the file's icon, its name and its size.
fn render_attachment(label: &SharedString, cx: &mut BlockContext) -> AnyElement {
    div()
        .pl(cx.margins.gutter.full_width())
        .h_full()
        .flex()
        .items_center()
        .child(
            h_flex()
                .debug_selector(|| "attachment".into())
                .gap_1p5()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER))
                .bg(color(style::ELEMENT_BACKGROUND))
                .child(
                    Icon::new(IconName::File)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(
                    Label::new(label.clone())
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
        )
        .into_any_element()
}

/// The result of a task on the runtime, with the failure of either as text.
fn flatten<T>(
    result: Result<Result<T, trama_runtime::RuntimeError>, tokio::task::JoinError>,
) -> Result<T, String> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

fn render_code(
    code: &str,
    highlights: &[(Range<usize>, HighlightStyle)],
    occurrence: usize,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 4.)
        .h_full()
        .child(
            div()
                .debug_selector(move || {
                    if occurrence == 0 {
                        "code-block".to_owned()
                    } else {
                        format!("code-block-{}", occurrence + 1)
                    }
                })
                .size_full()
                .px_3()
                .py(line_height / 4.)
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER))
                .bg(color(style::CODE_BACKGROUND))
                .font_family(CODE_FONT)
                .text_size(px(CODE_FONT_SIZE))
                .line_height(line_height)
                .text_color(color(style::TEXT))
                .child(StyledText::new(code.to_owned()).with_highlights(highlights.to_vec())),
        )
        .into_any_element()
}

fn render_table(rows: &[Vec<String>], cx: &mut BlockContext) -> AnyElement {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let line_height = cx.line_height;
    let row = |cells: &Vec<String>, header: bool| {
        h_flex()
            .h(line_height)
            .border_b_1()
            .border_color(color(style::BORDER))
            .children((0..columns).map(|index| {
                div()
                    .flex_1()
                    .px_2()
                    .overflow_hidden()
                    .when(header, |this| this.font_weight(FontWeight::BOLD))
                    .child(cells.get(index).cloned().unwrap_or_default())
            }))
    };
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .child(
            v_flex()
                .debug_selector(|| "table".into())
                .mt(line_height / 2.)
                .border_1()
                .rounded_sm()
                .border_color(color(style::BORDER))
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(index, cells)| row(cells, index == 0)),
                ),
        )
        .into_any_element()
}

fn render_transcript_block(
    block: &Block,
    view: &WeakEntity<ThreadView>,
    form: Option<&Entity<RequestForm>>,
    cx: &mut BlockContext,
) -> AnyElement {
    match block {
        Block::Avatar => render_avatar("user-avatar", cx),
        Block::Fold {
            key, label, open, ..
        } => render_fold(key, label, *open, view, cx),
        Block::Action(action) => {
            let highlighted = view.upgrade().is_some_and(|view| {
                view.read(cx.app).terminals.highlighted_call.as_deref() == Some(action.id.as_str())
            });
            render_action(action, highlighted, cx)
        }
        Block::Queue(messages) => render_queue(messages, cx),
        Block::Request(card) => render_request(card, view, form, cx),
        Block::Land(report) => render_land_result(report, cx),
        Block::AgentAvatar => {
            let provider = view.upgrade().and_then(|view| {
                let store = view.read(cx.app).store().read(cx.app);
                store.next_model().map(|model| model.provider.clone())
            });
            subagents::render_agent_avatar(composer_bar::provider_icon(provider.as_deref()), cx)
        }
        Block::Subagent(card) => subagents::render_subagent_card(card, view, cx),
        Block::Comments {
            key,
            comments,
            open,
        } => render_comments(key, comments, *open, view, cx),
    }
}

/// The result a land thread sent back (#153), as the reference's "Merged changes into" or "Merge
/// Failed" event, with the commit and the state of CI.
fn render_land_result(report: &trama_core::LandReport, cx: &mut BlockContext) -> AnyElement {
    let landed = report.outcome == trama_core::LandOutcome::Landed;
    let (name, icon, tint) = if landed {
        ("merged", IconName::Check, Color::Success)
    } else {
        ("failed", IconName::XCircle, Color::Error)
    };
    let details = crate::transcript::land_details(report).join(" · ");
    h_flex()
        .debug_selector(move || format!("land-result-{name}"))
        .pl(cx.margins.gutter.full_width())
        .h(cx.line_height)
        .gap_1p5()
        .child(Icon::new(icon).size(IconSize::XSmall).color(tint))
        .child(Label::new(crate::transcript::land_title(report)))
        .when(!details.is_empty(), |this| {
            this.child(
                Label::new(details)
                    .color(Color::Muted)
                    .size(LabelSize::Small),
            )
        })
        .into_any_element()
}

/// The card of a request in the transcript (#138): what it asks and one button per answer, as the
/// reference's inline permission controls.
fn render_request(
    card: &RequestCard,
    view: &WeakEntity<ThreadView>,
    form: Option<&Entity<RequestForm>>,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    let key = card.key;
    let buttons = card.choices.iter().map(|choice| {
        let view = view.clone();
        let id = choice.id.clone();
        let submit = form.is_some() && id == "submit";
        let selector = format!("request-choice-{}", choice.id);
        div().debug_selector(move || selector).child(
            Button::new(
                SharedString::from(format!("request-{key}-{}", choice.id)),
                choice.label.clone(),
            )
            .style(ButtonStyle::Outlined)
            .size(ButtonSize::Compact)
            .on_click(move |_, window, cx| {
                view.update(cx, |view, cx| {
                    if submit {
                        view.submit_request(key, window, cx);
                    } else {
                        view.answer(key, &id, cx);
                    }
                })
                .ok();
            }),
        )
    });
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 4.)
        .h_full()
        .child(
            v_flex()
                .debug_selector(|| "request-card".into())
                .h_full()
                .max_w(px(REQUEST_WIDTH))
                .overflow_hidden()
                .px_3()
                .py(line_height / 4.)
                .gap(line_height / 4.)
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER_VARIANT))
                .bg(color(style::ELEMENT_BACKGROUND))
                .child(
                    h_flex()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Warning)
                                .size(IconSize::XSmall)
                                .color(Color::Warning),
                        )
                        .child(
                            Label::new(card.kind)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .child(
                            div()
                                .id(("request-title", key))
                                .flex_1()
                                .min_w_0()
                                .child(Label::new(card.text.clone()).truncate())
                                .tooltip(ui::Tooltip::text(card.text.clone())),
                        ),
                )
                .children(card.details.iter().enumerate().map(|(index, detail)| {
                    div()
                        .id(("request-detail", index))
                        .child(Label::new(detail.clone()).size(LabelSize::Small).truncate())
                        .tooltip(ui::Tooltip::text(detail.clone()))
                }))
                .when_some(form, |card, form| {
                    let view = view.clone();
                    card.child(
                        div()
                            .on_action(move |_: &crate::SubmitRequestForm, window, cx| {
                                view.update(cx, |view, cx| view.submit_request(key, window, cx))
                                    .ok();
                            })
                            .child(form.clone()),
                    )
                })
                .child(h_flex().gap_1().children(buttons)),
        )
        .into_any_element()
}

fn render_fold(
    key: &str,
    label: &str,
    open: bool,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let view = view.clone();
    let key = key.to_owned();
    let selector = format!("fold-{key}");
    h_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .pl(cx.margins.gutter.full_width())
        .h(cx.line_height)
        .gap_1()
        .cursor_pointer()
        .child(Label::new(label.to_owned()).color(Color::Muted))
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
            view.update(cx, |view, cx| view.toggle_fold(&key, window, cx))
                .ok();
        })
        .into_any_element()
}

fn render_action(action: &Action, highlighted: bool, cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    let selector = format!("action-{}", action.id);
    if action.kind == ActionKind::TerminalUpdate {
        return h_flex()
            .debug_selector(move || selector)
            .pl(cx.margins.gutter.full_width())
            .h(line_height)
            .child(
                Label::new(action.title.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .into_any_element();
    }
    if action.kind != ActionKind::Command {
        let verb = match action.kind {
            ActionKind::Read => "Read",
            ActionKind::Edit => "Edited",
            ActionKind::Search => "Searched",
            ActionKind::List => "Listed",
            ActionKind::Other if action.tool == "read_tool_output" => "Read:",
            ActionKind::Command | ActionKind::TerminalUpdate | ActionKind::Other => {
                action.tool.as_str()
            }
        };
        return h_flex()
            .debug_selector(move || selector)
            .pl(cx.margins.gutter.full_width())
            .h(line_height)
            .gap_1p5()
            .child(
                Label::new(verb.to_owned())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .font_family(CODE_FONT)
                    .text_size(px(CODE_FONT_SIZE))
                    .text_color(color(style::TEXT_MUTED))
                    .child(action.title.clone()),
            )
            .into_any_element();
    }
    render_command_action(action, highlighted, selector, cx)
}

fn render_command_action(
    action: &Action,
    highlighted: bool,
    selector: String,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    let output: String = action
        .output
        .as_deref()
        .unwrap_or_default()
        .lines()
        .take(OUTPUT_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 8.)
        .h_full()
        .child(
            v_flex()
                .debug_selector(move || selector)
                .size_full()
                .px_3()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(color(if highlighted {
                    style::ACCENT
                } else {
                    style::BORDER
                }))
                .bg(color(style::TERMINAL_BACKGROUND))
                .font_family(CODE_FONT)
                .text_size(px(CODE_FONT_SIZE))
                .child(
                    h_flex()
                        .h(line_height)
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .when(highlighted, |title| {
                                    let id = action.id.clone();
                                    title.debug_selector(move || {
                                        format!("highlighted-tool-call-{id}")
                                    })
                                })
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_color(color(style::TEXT_MUTED))
                                .whitespace_nowrap()
                                .child(action.title.clone()),
                        )
                        .child(render_card_controls(action)),
                )
                .child(
                    div()
                        .line_height(line_height)
                        .whitespace_nowrap()
                        .text_color(if action.failed {
                            color(style::TEXT_ERROR)
                        } else {
                            color(style::TEXT)
                        })
                        .child(output),
                ),
        )
        .into_any_element()
}

/// The top right of a command's card: the chevron and, once the command ended, how long it ran,
/// as the reference's `terminal-header-controls` and `terminal-execution-timing`.
fn render_card_controls(action: &Action) -> impl IntoElement {
    h_flex()
        .flex_none()
        .gap_1()
        .child(
            Icon::new(IconName::ChevronDown)
                .size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .when_some(action.duration_ms, |this, duration| {
            let label = crate::transcript::duration_label(duration);
            let selector = format!("terminal-execution-timing-{label}");
            this.child(
                div()
                    .debug_selector(move || selector)
                    .font_family(PROSE_FONT)
                    .text_size(px(11.))
                    .text_color(color(style::TEXT_TERTIARY))
                    .child(label),
            )
        })
}

fn render_queue(messages: &[String], cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    v_flex()
        .debug_selector(|| "queue".into())
        .pl(cx.margins.gutter.full_width())
        .child(
            h_flex()
                .h(line_height)
                .gap_1()
                .child(
                    Icon::new(IconName::ListTodo)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(Label::new(crate::transcript::QUEUED).color(Color::Muted)),
        )
        .children(messages.iter().enumerate().map(|(index, message)| {
            h_flex()
                .debug_selector(move || format!("queued-{index}"))
                .h(line_height)
                .pl_4()
                .child(Label::new(message.clone()).truncate())
        }))
        .into_any_element()
}

fn hidden_placeholder() -> FoldPlaceholder {
    FoldPlaceholder {
        render: Arc::new(|_, _, _| gpui::Empty.into_any_element()),
        constrain_width: false,
        merge_adjacent: false,
        type_tag: Some(TypeId::of::<MarkdownFold>()),
        collapsed_text: None,
    }
}

fn bullet_placeholder() -> FoldPlaceholder {
    FoldPlaceholder {
        render: Arc::new(|_, _, _| {
            div()
                .w(px(18.))
                .text_color(color(style::TEXT_MUTED))
                .child("•")
                .into_any_element()
        }),
        ..hidden_placeholder()
    }
}

fn bold() -> HighlightStyle {
    HighlightStyle {
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    }
}

fn italic() -> HighlightStyle {
    HighlightStyle {
        font_style: Some(FontStyle::Italic),
        ..HighlightStyle::default()
    }
}

fn code() -> HighlightStyle {
    HighlightStyle {
        background_color: Some(color(style::CODE_BACKGROUND)),
        ..HighlightStyle::default()
    }
}

fn link() -> HighlightStyle {
    HighlightStyle {
        color: Some(color(style::ACCENT)),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color(style::ACCENT)),
            wavy: false,
        }),
        ..HighlightStyle::default()
    }
}

fn muted_style() -> HighlightStyle {
    HighlightStyle {
        color: Some(color(style::TEXT_MUTED)),
        font_style: Some(FontStyle::Italic),
        ..HighlightStyle::default()
    }
}

impl Render for ThreadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut context = KeyContext::default();
        context.add(KEY_CONTEXT);
        let send_context = if self.send_with_modifier {
            SEND_WITH_MODIFIER_CONTEXT
        } else {
            SEND_WITH_ENTER_CONTEXT
        };
        if self.picker_takes_keys(cx) {
            context.add(prefixes::PICKER_CONTEXT);
        }
        let view = Self::with_selector_actions(Self::with_picker_actions(v_flex(), cx), cx);
        let view = Self::with_diagram_actions(Self::with_vim_search_actions(view, cx), cx);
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
            .on_action(cx.listener(|this, _: &OpenSubagentAsPrimary, _, cx| {
                if !this.open_subagent_at_caret(cx) {
                    cx.propagate();
                }
            }))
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
