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
use std::path::{Path, PathBuf};
use std::{any::TypeId, ops::Range, sync::Arc};

use editor::{
    Editor, EditorEvent, EditorMode, FoldPlaceholder, HighlightKey, MultiBuffer, MultiBufferOffset,
    PathKey, SelectionEffects, SizingBehavior, ToOffset as _,
    actions::{MoveToEnd, Paste},
    display_map::{
        BlockContext, BlockPlacement, BlockProperties, BlockStyle, Crease, CustomBlockId,
    },
    scroll::Autoscroll,
};
use gpui::{
    ClipboardEntry, ElementId, Entity, ExternalPaths, Focusable as _, FontStyle, FontWeight,
    Global, HighlightStyle, Image, ImageFormat, KeyContext, KeystrokeEvent, MouseButton,
    StyledText, Subscription, TextStyleRefinement, UnderlineStyle, WeakEntity, anchored, deferred,
    img,
};
use language::{Buffer, Capability, Point, language_settings::SoftWrap};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenu, PopoverMenuHandle};

use crate::attention::{RequestCard, usage_limit_notice};
use crate::composer;
use crate::composer_settings::{self, ComposerSettings, ImageDisplay, modifier_label};
use crate::drawing::{self, DrawingKey, DrawingKind, Drawn};
use crate::highlight;
use crate::markdown::{
    Preview, caret_line, checkout_file_url, is_web_link, link_at, preview_sections,
};
use crate::mention_picker::{Picker, SkillChoice};
use crate::request_form::RequestForm;
use crate::style::{self, color};
use crate::terminal::{
    InlineTerminal, InlineTerminalEvent, RUNNING_TERMINALS, TERMINAL_ROWS, ThreadTerminals,
    ThreadTerminalsEvent,
};
use crate::thread_store::{STALE_EDIT, ThreadStore};
use crate::transcript::{Action, ActionKind, Block, Document, OUTPUT_LINES, located_entries};
use crate::{
    AddProject, CancelGeneration, HighlightSelection, HighlightSelectionWithNote,
    OpenInteractiveShell, OpenLinkAtCursor, SendMessage, SendMessageToFork,
};

mod attached_projects;
mod composer_bar;
mod land_menu;
mod prefixes;
pub use attached_projects::{ADD_PROJECT_TO_THREAD, OPEN_GIT_PROJECT, REMOVE_PROJECT};
pub use composer_bar::{
    COMPACT_NOW, COMPACTING, CONTEXT_UNAVAILABLE, HIDE_CONTEXT_BREAKDOWN, VIEW_CONTEXT_BREAKDOWN,
    breakdown_rows, tokens, usage_description, used_share,
};
pub use land_menu::{
    CREATE_MERGE_SKILL, CREATE_MERGE_SKILL_DESCRIPTION, FINDING_MERGE_SKILLS, MERGE, MERGE_CHANGES,
    MERGE_DESCRIPTION, RETRY_FINDING_MERGE_SKILLS, RUNS_MERGE_SKILL, SKILL_DISCOVERY_FAILED,
    SUBMIT_DRAFT_FIRST, WAIT_FOR_RESPONSE, merge_button,
};
use trama_core::{Highlight, HighlightId, MessageId};
use trama_runtime::{NewHighlight, TerminalId};

/// Rows of the transcript an inline terminal takes: its screen, its header and the padding.
const TERMINAL_BLOCK_ROWS: u32 = TERMINAL_ROWS as u32 + 1;
/// Rows taken by a rendered heading, so its larger text fits.
const HEADING_ROWS: u32 = 2;
/// Width of a request's card, as the column of the transcript.
const REQUEST_WIDTH: f32 = 640.0;
/// Width of an image at the column's width, in the draft and the transcript.
const IMAGE_WIDTH: f32 = 560.0;
/// Rows below the "image ⌄" label taken by the expanded image (at the 21 px prose line).
const IMAGE_ROWS: u8 = 18;
/// Rows below the label taken by a thumbnail, and its widest.
const THUMBNAIL_ROWS: u8 = 6;
const THUMBNAIL_WIDTH: f32 = 180.0;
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

/// The key context of the note typed for a new highlight.
pub const HIGHLIGHT_NOTE_CONTEXT: &str = "HighlightNote";

/// The reference's warning while the person edits an earlier prompt.
pub const EDIT_WARNING_TITLE: &str = "You're editing an earlier message";
pub const EDIT_WARNING: &str = "Sending this edit will remove later messages and stop any \
in-progress response. Press Escape to cancel editing.";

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

/// Whether the person chose "Don't show this again" on the warning of an edit. As in the
/// reference, it lasts while the app runs.
#[derive(Default)]
struct EditWarningDismissed(bool);

impl Global for EditWarningDismissed {}

/// The earlier prompt the person edits in place.
#[derive(Debug, Clone)]
struct Editing {
    message: MessageId,
    /// Its text in the store's document.
    range: Range<usize>,
    original: String,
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
    /// The images of the draft and the transcript, by the source of their line.
    images: HashMap<String, Arc<Image>>,
    /// The images of the thread being read from their assets.
    loading: HashSet<String>,
    pending_image_saves: usize,
    send_after_image_save: Option<DraftSend>,
    /// The images the person folded or unfolded, by source; the others follow the setting.
    folded: HashMap<String, HashMap<usize, bool>>,
    image_display: ImageDisplay,
    /// The Mermaid diagrams and the formulas of the document (#148), drawn or being drawn.
    drawings: HashMap<DrawingKey, Drawn>,
    /// The occurrences of each diagram source the person switched to Source.
    drawing_sources: HashMap<String, HashSet<usize>>,
    paste_attachment_chars: usize,
    blocks: Vec<CustomBlockId>,
    /// The text and caret line of the last markdown pass, so a pass runs only on a change.
    rendered: Option<(String, usize)>,
    settings_file: PathBuf,
    send_with_modifier: bool,
    send_menu_open: bool,
    /// The menu of the transcript a right click opened, with the message clicked (#142).
    thread_menu: Option<ThreadMenu>,
    /// The thread's inline terminals (#146), the ones the transcript shows and the composer bar's
    /// menu of them.
    terminals: Entity<ThreadTerminals>,
    inline_terminals: Vec<TerminalId>,
    terminal_blocks: HashMap<TerminalId, CustomBlockId>,
    terminal_events: HashMap<TerminalId, Subscription>,
    terminal_menu: PopoverMenuHandle<ContextMenu>,
    /// The menu of "Add Project to Thread" (#150).
    add_project_menu: PopoverMenuHandle<ContextMenu>,
    /// The menu of the Merge button in the title strip (#153).
    merge_menu: PopoverMenuHandle<ContextMenu>,
    /// The composer bar's ring, model and runner menus (#151).
    bar: composer_bar::BarMenus,
    /// The `@` or `/` picker of the word at the caret (#147), and the start of a word whose
    /// picker the person closed.
    picker: Option<Picker>,
    picker_dismissed: Option<usize>,
    picker_scroll: gpui::ScrollHandle,
    picker_file_search: Option<gpui::Task<()>>,
    /// The skills the person can invoke, read for the current picker.
    skills: Option<Vec<SkillChoice>>,
    picker_skills_load: Option<gpui::Task<()>>,
    /// The highlight that waits for the note the person types (#149).
    pending_note: Option<PendingNote>,
    _subscriptions: Vec<Subscription>,
}

/// A highlight with a note, while the person types the note.
struct PendingNote {
    highlight: NewHighlight,
    editor: Entity<Editor>,
    position: gpui::Point<Pixels>,
}

#[derive(Clone, Copy)]
enum DraftSend {
    Normal,
    Now,
    Fork,
}

/// The transcript's context menu: where it opened, the selected message and the selected excerpt,
/// captured before a refresh.
#[derive(Debug, Clone)]
struct ThreadMenu {
    target: Option<ForkTarget>,
    link: Option<String>,
    position: gpui::Point<Pixels>,
    selection: Option<NewHighlight>,
}

#[derive(Debug, Clone, Copy)]
enum ForkTarget {
    Message(MessageId),
    Latest,
}

/// The reference's description of "Start Review".
pub const START_REVIEW_DESCRIPTION: &str = "Creates a fork that walks through the changes.";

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
        let draft = cx.new(|cx| Buffer::local("", cx));
        let multibuffer = cx.new(|_| MultiBuffer::without_headers(Capability::ReadWrite));
        let editor = cx.new(|cx| transcript_editor(multibuffer.clone(), window, cx));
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
                this.refresh_model_menu(window, cx);
                cx.notify();
            }),
            cx.on_release_in(window, |this, window, cx| {
                for drawn in this.drawings.drain().map(|(_, drawn)| drawn) {
                    if let Drawn::Ready(image) = drawn {
                        cx.drop_image(image, Some(window));
                    }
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
            images: HashMap::new(),
            loading: HashSet::new(),
            pending_image_saves: 0,
            send_after_image_save: None,
            folded: HashMap::new(),
            image_display: composer.image_display,
            drawings: HashMap::new(),
            drawing_sources: HashMap::new(),
            paste_attachment_chars: composer.paste_attachment_chars,
            blocks: Vec::new(),
            rendered: None,
            settings_file,
            send_with_modifier: composer.send_with_modifier,
            send_menu_open: false,
            thread_menu: None,
            terminals,
            inline_terminals: Vec::new(),
            terminal_blocks: HashMap::new(),
            terminal_events: HashMap::new(),
            terminal_menu: PopoverMenuHandle::default(),
            add_project_menu: PopoverMenuHandle::default(),
            merge_menu: PopoverMenuHandle::default(),
            bar: composer_bar::BarMenus::default(),
            picker: None,
            picker_dismissed: None,
            picker_scroll: gpui::ScrollHandle::new(),
            picker_file_search: None,
            skills: None,
            picker_skills_load: None,
            pending_note: None,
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

    /// Gives the image a name the draft's markdown can show, as `![image](name)`.
    pub fn add_image(&mut self, name: &str, image: Arc<Image>) {
        self.images.insert(name.to_owned(), image);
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

    /// The earlier prompt the person edits in place, if she edits one.
    pub fn edited_message(&self) -> Option<MessageId> {
        self.editing.as_ref().map(|editing| editing.message)
    }

    /// The text of the prompt the person edits, as she has it now.
    pub fn edited_text(&self, cx: &App) -> Option<String> {
        self.editing.as_ref().map(|_| self.edited.read(cx).text())
    }

    /// Whether the view shows the warning of an edit of an earlier prompt.
    pub fn shows_edit_warning(&self, cx: &App) -> bool {
        self.editing.is_some()
            && !cx
                .try_global::<EditWarningDismissed>()
                .is_some_and(|dismissed| dismissed.0)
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

    /// Hides the warning of an edit while the app runs, as "Don't show this again".
    pub fn dismiss_edit_warning(&mut self, cx: &mut Context<Self>) {
        cx.set_global(EditWarningDismissed(true));
        cx.notify();
    }

    /// Starts editing the earlier prompt in place, with the caret where it was. A message the
    /// transcript does not show as an editable prompt is left alone.
    pub fn edit_prompt(&mut self, message: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.pending_image_saves > 0 {
            return;
        }
        let Some(prompt) = self
            .document
            .prompts
            .iter()
            .find(|prompt| prompt.message == message)
            .cloned()
        else {
            return;
        };
        let selections = self.selection_offsets(cx);
        let text = self.document.text.clone();
        let range = prompt.range;
        self.history.update(cx, |history, cx| {
            history.set_text(before(&text, &range), cx)
        });
        let original = text[range.clone()].to_owned();
        self.edited
            .update(cx, |edited, cx| edited.set_text(original.as_str(), cx));
        self.tail
            .update(cx, |tail, cx| tail.set_text(after(&text, &range), cx));
        self.editing = Some(Editing {
            message,
            range,
            original,
        });
        self.set_excerpts(cx);
        // The document reads as before, so the offsets of the caret hold.
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections_| {
                selections_.select_ranges(selections);
            });
        });
        self.rendered = None;
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        cx.notify();
    }

    /// Gives up the edit of the earlier prompt: the transcript reads as it was.
    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        let text = self.document.text.clone();
        self.history
            .update(cx, |history, cx| history.set_text(text.as_str(), cx));
        self.edited.update(cx, |edited, cx| edited.set_text("", cx));
        self.tail.update(cx, |tail, cx| tail.set_text("", cx));
        self.set_excerpts(cx);
        let at = MultiBufferOffset(editing.range.end);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at..at]);
            });
        });
        self.rendered = None;
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        cx.notify();
    }

    /// Sends the edited prompt in place of the earlier one; an edit that changed nothing just
    /// ends, and an empty one is not sent.
    fn send_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let text = self.edited.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let message = editing.message;
        let unchanged = text == editing.original.trim();
        self.cancel_edit(window, cx);
        if unchanged {
            return;
        }
        self.store
            .update(cx, |store, cx| store.edit(message, text, cx));
        self.editor
            .update(cx, |editor, cx| editor.move_to_end(&MoveToEnd, window, cx));
    }

    /// Starts editing an earlier prompt when the person types in it, before the keystroke reaches
    /// the editor, which then edits the prompt's own buffer.
    fn intercept_edits(cx: &mut Context<Self>) -> Subscription {
        let view = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if !edits_text(event) {
                return;
            }
            view.update(cx, |view, cx| {
                if view.editing.is_some() || !view.editor.focus_handle(cx).is_focused(window) {
                    return;
                }
                if opens_shell(event) && view.caret_at_draft_line_start(cx) {
                    cx.stop_propagation();
                    view.open_terminal(cx);
                    return;
                }
                // In Vim, a printable key can be a command instead of text input.
                if crate::vim_mode::enabled(cx)
                    && view.editor.update(cx, |editor, cx| {
                        !matches!(
                            editor
                                .key_context(window, cx)
                                .get("vim_mode")
                                .map(AsRef::as_ref),
                            None | Some("insert" | "replace")
                        )
                    })
                {
                    return;
                }
                let selections = view.selection_offsets(cx);
                let history = view.document.text.len();
                let prompt = selections.first().and_then(|first| {
                    let prompt = view.document.prompt_at(first.start.0)?;
                    selections
                        .iter()
                        .all(|range| {
                            range.start.0 >= prompt.range.start
                                && range.end.0 <= prompt.range.end
                                && range.end.0 <= history
                        })
                        .then_some(prompt.message)
                });
                if let Some(message) = prompt {
                    view.edit_prompt(message, window, cx);
                }
            })
            .ok();
        })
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

    /// The transcript as the view shows it: the store's, with the edited prompt's text in place.
    fn shown(&self, cx: &App) -> Document {
        match &self.editing {
            Some(editing) => self
                .document
                .with_prompt_text(&editing.range, &self.edited.read(cx).text()),
            None => self.document.clone(),
        }
    }

    /// The thread's inline terminals (#146).
    pub const fn terminals(&self) -> &Entity<ThreadTerminals> {
        &self.terminals
    }

    /// Moves the focus to the composer, as a click on it does.
    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// Opens a shell in the transcript ("Create Inline Terminal", or `!` at the start of a
    /// composer line), which takes the focus once it runs.
    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        self.thread_menu = None;
        self.terminals.update(cx, ThreadTerminals::open);
        cx.notify();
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

    /// Follows the thread's terminals: the transcript shows the inline ones, and the focus goes
    /// back to the composer when one releases it.
    fn sync_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_menu.is_deployed() && self.terminals.read(cx).running(cx).is_empty() {
            self.terminal_menu.hide(cx);
        }
        let terminals = self.terminals.read(cx);
        let all: Vec<Entity<InlineTerminal>> = terminals.all().to_vec();
        let inline: Vec<TerminalId> = terminals
            .inline(cx)
            .iter()
            .map(|terminal| terminal.read(cx).id())
            .collect();
        self.terminal_events
            .retain(|id, _| all.iter().any(|terminal| terminal.read(cx).id() == *id));
        for terminal in all {
            let id = terminal.read(cx).id();
            if self.inline_terminals.contains(&id)
                && !inline.contains(&id)
                && terminal.focus_handle(cx).is_focused(window)
            {
                self.focus_composer(window, cx);
            }
            if self.terminal_events.contains_key(&id) {
                continue;
            }
            let subscription =
                cx.subscribe_in(
                    &terminal,
                    window,
                    |this, _, event, window, cx| match event {
                        InlineTerminalEvent::Released => {
                            window.focus(&this.editor.focus_handle(cx), cx);
                            cx.notify();
                        }
                    },
                );
            self.terminal_events.insert(id, subscription);
        }
        if inline != self.inline_terminals {
            self.inline_terminals = inline;
            self.rendered = None;
            self.render_markdown(window, cx);
        }
        cx.notify();
    }

    /// Whether the composer bar's menu of the thread's terminals is open.
    pub fn terminal_menu_open(&self) -> bool {
        self.terminal_menu.is_deployed()
    }

    /// Opens or closes the composer bar's menu of the thread's terminals.
    pub fn toggle_terminal_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_menu.toggle(window, cx);
    }

    /// "Bring Inline": the terminal comes back to the transcript and takes the focus.
    pub fn bring_terminal_inline(
        &mut self,
        id: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminals.update(cx, |terminals, cx| {
            terminals.set_background(id, false, cx);
        });
        self.sync_terminals(window, cx);
        self.focus_terminal(id, window, cx);
    }

    /// "Scroll to Terminal": the transcript shows the terminal, which takes the focus.
    pub fn focus_terminal(&mut self, id: TerminalId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(&block) = self.terminal_blocks.get(&id)
            && let Some(terminal) = self.terminals.read(cx).terminal(id, cx)
        {
            self.editor.update(cx, |editor, cx| {
                if let Some(row) = editor.row_for_block(block, cx) {
                    let mut position = editor.scroll_position(cx);
                    position.y = f64::from(row.0);
                    editor.set_scroll_position(position, window, cx);
                }
            });
            window.focus(&terminal.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// "Stop Process".
    pub fn stop_terminal(&mut self, id: TerminalId, cx: &mut Context<Self>) {
        self.terminals.read(cx).stop(id);
    }

    /// "Stop All Terminals".
    pub fn stop_all_terminals(&mut self, cx: &mut Context<Self>) {
        self.terminals.read(cx).stop_all();
    }

    /// Whether ⌘↩ sends and ↩ breaks the line, or ↩ sends.
    pub const fn sends_with_modifier(&self) -> bool {
        self.send_with_modifier
    }

    /// Whether the image of the line with the source is folded under its "image ⌄" label: as
    /// the person left it, or as `thread_layout.image_display` says.
    pub fn image_folded(&self, source: &str) -> bool {
        self.image_occurrence_folded(source, 0)
    }

    fn image_occurrence_folded(&self, source: &str, occurrence: usize) -> bool {
        self.folded
            .get(source)
            .and_then(|folded| folded.get(&occurrence))
            .copied()
            .unwrap_or(self.image_display == ImageDisplay::Collapsed)
    }

    /// Folds or unfolds the image of the line with the source under its "image ⌄" label.
    pub fn toggle_image(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_image_occurrence(source, 0, window, cx);
    }

    fn toggle_image_occurrence(
        &mut self,
        source: &str,
        occurrence: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folded = !self.image_occurrence_folded(source, occurrence);
        self.folded
            .entry(source.to_owned())
            .or_default()
            .insert(occurrence, folded);
        self.rendered = None;
        self.render_markdown(window, cx);
        cx.notify();
    }

    /// Pastes into the draft (L40): an image becomes an asset of the thread with its line, and a
    /// text from the size of `composer.paste_attachment_chars` becomes an attachment. Anything
    /// else, or a paste outside the draft, goes on to the editor.
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.caret_in_draft(cx).is_none() {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let mut images = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    images.push((image.bytes.clone(), image.format));
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    images.extend(paths.paths().iter().filter_map(|path| image_file(path)));
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if !images.is_empty() {
            cx.stop_propagation();
            for (bytes, format) in images {
                self.attach_image(bytes, format, window, cx);
            }
            return;
        }
        let pasted = item
            .text()
            .and_then(|text| composer::pasted(&text, self.paste_attachment_chars));
        if let Some(attachment) = pasted {
            cx.stop_propagation();
            let line = self.store.update(cx, |store, _| {
                let id = store.add_attachment(attachment.clone());
                composer::attachment_line(&id, &attachment)
            });
            self.insert_line(&line, window, cx);
        }
    }

    /// Takes the image files dropped on the thread into the draft, as a paste of them.
    pub fn drop_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        for (bytes, format) in paths.iter().filter_map(|path| image_file(path)) {
            self.attach_image(bytes, format, window, cx);
        }
    }

    /// Keeps the image as an asset of the thread, then puts its line in the draft.
    fn attach_image(
        &mut self,
        bytes: Vec<u8>,
        format: ImageFormat,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(media_type) = composer::media_type(&format!("image.{}", format.extension()))
        else {
            self.store
                .update(cx, |store, cx| store.report(UNSUPPORTED_IMAGE, cx));
            return;
        };
        self.pending_image_saves += 1;
        let image = Arc::new(Image::from_bytes(format, bytes.clone()));
        let saved = self.store.read(cx).save_image(bytes, media_type);
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            this.update_in(cx, |this, window, cx| {
                this.pending_image_saves -= 1;
                match flatten(saved) {
                    Ok(block) => {
                        let line = composer::image_line(&block.asset);
                        this.images.insert(asset_source(&block.asset), image);
                        this.insert_line(&line, window, cx);
                    }
                    Err(error) => {
                        this.send_after_image_save = None;
                        this.store.update(cx, |store, cx| store.report(&error, cx));
                    }
                }
                if this.pending_image_saves == 0
                    && let Some(send) = this.send_after_image_save.take()
                {
                    this.submit_draft(send, window, cx);
                }
            })
            .ok();
        })
        .detach();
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

    /// Reads the thread's images that the document shows and the view does not have yet.
    fn load_images(&mut self, sources: Vec<String>, window: &Window, cx: &Context<Self>) {
        for source in sources {
            let Some(asset) = source.strip_prefix(composer::ASSET_SCHEME) else {
                continue;
            };
            if self.images.contains_key(&source) || !self.loading.insert(source.clone()) {
                continue;
            }
            let format = composer::media_type(asset).and_then(ImageFormat::from_mime_type);
            let read = self.store.read(cx).read_image(asset.to_owned());
            cx.spawn_in(window, async move |this, cx| {
                let read = flatten(read.await);
                this.update_in(cx, |this, window, cx| match (read, format) {
                    (Ok(bytes), Some(format)) => {
                        this.images
                            .insert(source, Arc::new(Image::from_bytes(format, bytes)));
                        this.rendered = None;
                        this.render_markdown(window, cx);
                        cx.notify();
                    }
                    (Err(error), _) => {
                        tracing::warn!(%error, "an image of the thread could not be read");
                    }
                    (Ok(_), None) => {}
                })
                .ok();
            })
            .detach();
        }
    }

    /// Draws the diagrams and formulas the document shows, and lets go of the ones it no longer
    /// shows.
    fn draw(&mut self, keys: HashSet<DrawingKey>, window: &mut Window, cx: &mut Context<Self>) {
        self.drawings.retain(|key, drawn| {
            if keys.contains(key) {
                return true;
            }
            if let Drawn::Ready(image) = drawn {
                cx.drop_image(image.clone(), Some(window));
            }
            false
        });
        let missing: Vec<DrawingKey> = keys
            .into_iter()
            .filter(|key| !self.drawings.contains_key(key))
            .collect();
        if missing.is_empty() {
            return;
        }
        let theme = drawing::mermaid_theme(cx);
        for key in missing {
            let job = key.clone();
            let renderer = cx.svg_renderer();
            let theme = theme.clone();
            let task = cx.spawn_in(window, async move |this, cx| {
                let key = job.clone();
                let drawn = cx
                    .background_spawn(async move {
                        // A source the renderers choke on is shown as code, not a crash.
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            drawing::svg(&job, &theme)
                                .and_then(|svg| drawing::rasterize(&renderer, &svg))
                        }))
                        .unwrap_or_else(|_| Err("the renderer panicked".to_owned()))
                    })
                    .await;
                this.update_in(cx, |this, window, cx| {
                    let drawn = match drawn {
                        Ok(image) => Drawn::Ready(image),
                        Err(error) => {
                            tracing::debug!(%error, kind = ?key.kind, "a drawing did not render");
                            Drawn::Failed
                        }
                    };
                    if let Some(slot) = this.drawings.get_mut(&key) {
                        *slot = drawn;
                        this.rendered = None;
                        this.render_markdown(window, cx);
                        cx.notify();
                    }
                })
                .ok();
            });
            self.drawings.insert(key, Drawn::Pending { _task: task });
        }
    }

    /// How many diagrams and formulas of the document are still being drawn.
    pub fn pending_drawings(&self) -> usize {
        self.drawings
            .values()
            .filter(|drawn| matches!(drawn, Drawn::Pending { .. }))
            .count()
    }

    /// Switches a diagram between its drawing ("Preview") and its source ("Source").
    pub fn show_drawing_source(
        &mut self,
        source: &str,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_drawing_occurrence_source(source, 0, show, window, cx);
    }

    fn show_drawing_occurrence_source(
        &mut self,
        source: &str,
        occurrence: usize,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = if show {
            self.drawing_sources
                .entry(source.to_owned())
                .or_default()
                .insert(occurrence)
        } else {
            self.drawing_sources
                .get_mut(source)
                .is_some_and(|shown| shown.remove(&occurrence))
        };
        if changed {
            self.rendered = None;
            self.render_markdown(window, cx);
            cx.notify();
        }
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
        if self.pending_image_saves > 0 {
            self.send_after_image_save = Some(send);
            return;
        }
        let text = self.take_draft(window, cx);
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
            cx.open_url(&page);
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

    /// Chooses the send keys and keeps the choice in the settings.
    pub fn set_send_with_modifier(
        &mut self,
        value: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_with_modifier = value;
        self.send_menu_open = false;
        composer_settings::set_send_with_modifier(&self.settings_file, value);
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens or closes the menu of the send keys, as a right click on the send button does.
    pub fn toggle_send_menu(&mut self, cx: &mut Context<Self>) {
        self.send_menu_open = !self.send_menu_open;
        cx.notify();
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

    /// Activates Fork Thread for the message selected by the open transcript menu.
    pub fn fork_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.thread_menu.take().and_then(|menu| menu.target) else {
            return;
        };
        let message = match target {
            ForkTarget::Message(id) => Some(id),
            ForkTarget::Latest => None,
        };
        self.store.update(cx, |store, cx| store.fork(message, cx));
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// Start Review (L32): opens a fork that walks through the thread's changes.
    pub fn start_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.thread_menu = None;
        if !self.store.read(cx).can_start_review() {
            return;
        }
        self.store.update(cx, ThreadStore::start_review);
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// Whether the transcript's context menu is open.
    pub const fn thread_menu_open(&self) -> bool {
        self.thread_menu.is_some()
    }

    /// Opens the transcript's context menu at the position, acting on the offset, as a right click
    /// on the transcript does.
    pub fn open_thread_menu(
        &mut self,
        offset: usize,
        position: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected_range(cx);
        self.show_thread_menu(offset, selected, position, cx);
    }

    /// Opens the transcript's menu with the selection the editor has, which a right click passes
    /// along while the editor is busy with the click.
    fn show_thread_menu(
        &mut self,
        offset: usize,
        selected: Range<usize>,
        position: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.send_menu_open = false;
        let target = if self.editing.is_some() {
            None
        } else if self.document.text.is_empty() || offset > self.document.text.len() {
            Some(ForkTarget::Latest)
        } else {
            self.document.message_at(offset).map(ForkTarget::Message)
        };
        let selection = self.highlight_of(selected);
        let link = link_at(&self.document.text, offset).map(str::to_owned);
        self.thread_menu = Some(ThreadMenu {
            target,
            link,
            position,
            selection,
        });
        cx.notify();
    }

    /// Selects the range of the transcript, as dragging over it does.
    pub fn select_transcript(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = MultiBufferOffset(range.start)..MultiBufferOffset(range.end);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(
                SelectionEffects::scroll(Autoscroll::center()),
                window,
                cx,
                |selections| selections.select_ranges([range]),
            );
        });
    }

    /// Where the newest selection of the document is.
    pub fn selected_range(&self, cx: &App) -> Range<usize> {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let selection = editor.selections.newest_anchor();
        selection.start.to_offset(&snapshot).0..selection.end.to_offset(&snapshot).0
    }

    /// The text the newest selection of the document holds.
    pub fn selected_text(&self, cx: &App) -> String {
        let snapshot = self.editor.read(cx).buffer().read(cx).snapshot(cx);
        snapshot
            .text()
            .get(self.selected_range(cx))
            .unwrap_or_default()
            .to_owned()
    }

    /// The trimmed selection, when it falls entirely within a recorded message and no edit is open.
    fn highlight_of(&self, Range { start, end }: Range<usize>) -> Option<NewHighlight> {
        if self.editing.is_some() {
            return None;
        }
        let selected = self.document.text.get(start..end)?;
        let excerpt = selected.trim();
        if excerpt.is_empty() {
            return None;
        }
        let start = start + (selected.len() - selected.trim_start().len());
        let (message, offset) = self
            .document
            .highlight_anchor(start..start + excerpt.len())?;
        Some(NewHighlight {
            message,
            excerpt: excerpt.to_owned(),
            offset,
            note: None,
        })
    }

    /// Whether the transcript's menu offers to highlight the selection.
    pub fn thread_menu_highlights(&self) -> bool {
        self.thread_menu
            .as_ref()
            .is_some_and(|menu| menu.selection.is_some())
    }

    /// "Highlight Selection": keeps the selected excerpt as a highlight of the thread.
    pub fn highlight_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(highlight) = self.take_selection(cx) {
            self.store
                .update(cx, |store, cx| store.add_highlight(highlight, cx));
        }
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// "Highlight Selection With Note": asks for the note, and keeps the excerpt with it once
    /// the person confirms; ⎋ keeps nothing.
    pub fn highlight_selection_with_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let position = self
            .thread_menu
            .as_ref()
            .map_or_else(|| window.mouse_position(), |menu| menu.position);
        let Some(highlight) = self.take_selection(cx) else {
            cx.notify();
            return;
        };
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Add a note", window, cx);
            editor
        });
        window.focus(&editor.focus_handle(cx), cx);
        self.pending_note = Some(PendingNote {
            highlight,
            editor,
            position,
        });
        cx.notify();
    }

    /// Whether the view asks for the note of a new highlight.
    pub const fn asks_highlight_note(&self) -> bool {
        self.pending_note.is_some()
    }

    /// Replaces the note typed for the new highlight, as if the person typed it.
    pub fn set_highlight_note(&mut self, note: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = &self.pending_note {
            pending
                .editor
                .update(cx, |editor, cx| editor.set_text(note, window, cx));
        }
    }

    /// Keeps the new highlight with the note typed, as ↩ in the note does.
    pub fn confirm_highlight_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_note.take() else {
            return;
        };
        let note = pending.editor.read(cx).text(cx);
        let highlight = NewHighlight {
            note: Some(note),
            ..pending.highlight
        };
        self.store
            .update(cx, |store, cx| store.add_highlight(highlight, cx));
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// Drops the new highlight that waits for its note, as ⎋ in the note does.
    pub fn cancel_highlight_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_note = None;
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// The excerpt the open menu captured, or else the selection now; the menu closes.
    fn take_selection(&mut self, cx: &App) -> Option<NewHighlight> {
        match self.thread_menu.take() {
            Some(menu) => menu.selection,
            None => self.highlight_of(self.selected_range(cx)),
        }
    }

    /// Selects and scrolls to the saved excerpt, expanding its message's folds if needed.
    pub fn reveal_highlight(
        &mut self,
        highlight: HighlightId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() {
            return;
        }
        let highlight = self
            .store
            .read(cx)
            .highlights()
            .iter()
            .find(|kept| kept.id == highlight)
            .cloned();
        let Some(kept) = highlight else {
            return;
        };
        let range = self
            .document
            .locate(kept.message, &kept.excerpt, kept.offset)
            .or_else(|| self.expand_highlight(&kept, window, cx));
        let Some(range) = range else {
            return;
        };
        self.select_transcript(range, window, cx);
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    fn expand_highlight(
        &mut self,
        kept: &Highlight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let mut folds = self.document.closed_folds(kept.message).peekable();
        folds.peek()?;
        let mut toggled = self.toggled.clone();
        toggled.extend(folds.map(|key| (key.to_owned(), true)));
        let entries = located_entries(&self.store.read(cx).turns());
        let expanded = Document::with_messages(&entries, &toggled, &[], &[]);
        let range = expanded.locate(kept.message, &kept.excerpt, kept.offset)?;
        self.toggled = toggled;
        self.sync_history(window, cx);
        Some(range)
    }

    /// Tints the excerpts of the thread's highlights in the transcript.
    fn paint_highlights(&self, cx: &mut Context<Self>) {
        let ranges: Vec<Range<usize>> = if self.editing.is_some() {
            Vec::new()
        } else {
            self.store
                .read(cx)
                .highlights()
                .iter()
                .filter_map(|kept| {
                    self.document
                        .locate(kept.message, &kept.excerpt, kept.offset)
                })
                .collect()
        };
        self.editor.update(cx, |editor, cx| {
            editor.clear_highlights(HIGHLIGHTED, cx);
            if ranges.is_empty() {
                return;
            }
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let anchors = ranges
                .iter()
                .map(|range| {
                    snapshot.anchor_after(MultiBufferOffset(range.start))
                        ..snapshot.anchor_before(MultiBufferOffset(range.end))
                })
                .collect();
            editor.highlight_text(HIGHLIGHTED, anchors, highlighted_style(), cx);
        });
    }

    /// A right click on the transcript opens the view's own menu instead of the editor's.
    fn set_thread_menu(&self, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        self.editor.update(cx, |editor, _| {
            editor.set_custom_context_menu(move |editor, point, window, cx| {
                let offset = point.to_offset(&editor.display_snapshot(cx), language::Bias::Left);
                let position = window.mouse_position();
                let snapshot = editor.buffer().read(cx).snapshot(cx);
                let selection = editor.selections.newest_anchor();
                let selected =
                    selection.start.to_offset(&snapshot).0..selection.end.to_offset(&snapshot).0;
                view.update(cx, |view, cx| {
                    view.show_thread_menu(offset.0, selected, position, cx);
                })
                .ok();
                None
            });
        });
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
        // Outside an edit the transcript shows even when empty, so the draft starts after it.
        part(
            HISTORY,
            &self.history,
            !editing || !self.history.read(cx).text().is_empty(),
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
        if document == self.document {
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
        let in_draft = self.caret_in_draft(cx);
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
        if let Some(offset) = in_draft {
            self.put_caret_in_draft(offset, window, cx);
        }
        self.rendered = None;
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        self.editor.update(cx, |editor, cx| {
            editor.request_autoscroll(Autoscroll::newest(), cx);
        });
        cx.notify();
    }

    /// Whether the edit of the earlier prompt holds in the store's new document: the prompt and
    /// everything before it read as they did, and only what follows changed.
    fn keep_edit(&self, document: &Document) -> bool {
        let Some(editing) = &self.editing else {
            return false;
        };
        let end = editing.range.end;
        document
            .prompts
            .iter()
            .any(|prompt| prompt.message == editing.message && prompt.range == editing.range)
            && document.text.get(..end) == self.document.text.get(..end)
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

    /// Puts the caret back in the draft, at the offset, after the transcript above it changed.
    fn put_caret_in_draft(&self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft.read(cx).len();
        self.editor.update(cx, |editor, cx| {
            let end = editor.buffer().read(cx).snapshot(cx).len().0;
            let at = MultiBufferOffset(end - draft + offset.min(draft));
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at..at]);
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
        }
    }

    /// Restyles the transcript from its markdown. The line under the caret shows its markers,
    /// so the person edits the source; every other line shows the rendered form.
    fn render_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.editor.read(cx).buffer().read(cx).snapshot(cx);
        let text = snapshot.text();
        let caret = self
            .editor
            .read(cx)
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let line = caret_line(&text, caret);
        if self
            .rendered
            .as_ref()
            .is_some_and(|(last, previous_line)| *last == text && *previous_line == line)
        {
            return;
        }
        let draft_start = text.len() - self.draft.read(cx).len();
        let document = self.shown(cx);
        let plan = preview_sections(
            &text,
            caret,
            markdown_sections(&document, draft_start..text.len()),
        );
        let missing = plan
            .images
            .iter()
            .map(|line| image_source(&text[line.clone()]).to_owned())
            .filter(|source| !self.images.contains_key(source))
            .collect();
        self.load_images(missing, window, cx);
        self.draw(drawing_keys(&text, &plan), window, cx);
        let blocks = self.blocks(&document, &text, &plan, draft_start, cx);
        let mut terminals = Vec::new();
        for (index, (_, kind)) in blocks.iter().enumerate() {
            if let BlockKind::Terminal(terminal) = kind {
                terminals.push((index, terminal.read(cx).id()));
            }
        }
        let old_blocks = std::mem::take(&mut self.blocks);
        let muted = document.muted;
        self.blocks = self.editor.update(cx, |editor, cx| {
            apply_preview(editor, &plan, &muted, old_blocks, blocks, window, cx)
        });
        self.terminal_blocks = terminals
            .into_iter()
            .filter_map(|(index, id)| self.blocks.get(index).map(|&block| (id, block)))
            .collect();
        self.rendered = Some((text, line));
    }

    fn open_link(&self, cx: &mut Context<Self>) {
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
        if let Some(target) = target {
            self.open_link_target(target, cx);
        } else {
            cx.propagate();
        }
    }

    fn open_link_target(&self, target: &str, cx: &Context<Self>) {
        if is_web_link(target) {
            cx.open_url(target);
        } else if let Some(place) = self.store.read(cx).place()
            && let Some(url) = checkout_file_url(&place.root, target)
        {
            cx.open_url(url.as_str());
        }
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
        let mut blocks = vec![(draft_start..draft_start, BlockKind::Avatar)];
        // The inline terminals sit below the transcript, right above the composer.
        let last_line = draft_start.saturating_sub(1);
        for terminal in self.terminals.read(cx).inline(cx) {
            blocks.push((last_line..last_line, BlockKind::Terminal(terminal)));
        }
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
        for heading in &plan.headings {
            let title = SharedString::from(text[heading.text.clone()].to_string());
            blocks.push((
                heading.line.clone(),
                BlockKind::Heading(title, heading.level),
            ));
        }
        let thumbnail = self.image_display == ImageDisplay::Thumbnail;
        let mut occurrences = HashMap::new();
        for line in &plan.images {
            let source = image_source(&text[line.clone()]);
            let occurrence = occurrences.entry(source).or_insert(0);
            blocks.push((
                line.clone(),
                BlockKind::Image {
                    image: self.images.get(source).cloned(),
                    folded: self.image_occurrence_folded(source, *occurrence),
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

    /// The block of a diagram or a formula once it is drawn; before that, or when it does not
    /// draw, the caller shows it as code. `occurrences` counts the drawings of each kind, for
    /// their selectors.
    fn drawn_block(
        &self,
        kind: DrawingKind,
        source: &str,
        highlights: &[(Range<usize>, HighlightStyle)],
        occurrences: &mut HashMap<DrawingKind, usize>,
        source_occurrence: usize,
        cx: &Context<Self>,
    ) -> Option<BlockKind> {
        let key = DrawingKey {
            kind,
            source: source.to_owned(),
        };
        let Some(Drawn::Ready(image)) = self.drawings.get(&key) else {
            return None;
        };
        let occurrence = occurrences.entry(kind).or_insert(0);
        let block = BlockKind::Drawing(ShownDrawing {
            kind,
            image: image.clone(),
            showing_source: kind == DrawingKind::Mermaid
                && self
                    .drawing_sources
                    .get(source)
                    .is_some_and(|shown| shown.contains(&source_occurrence)),
            source: key.source,
            source_occurrence,
            highlights: highlights.to_vec(),
            occurrence: *occurrence,
            view: cx.entity().downgrade(),
        });
        *occurrence += 1;
        Some(block)
    }

    /// The reference's warning while the person edits an earlier prompt.
    fn render_edit_warning(cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .debug_selector(|| "edit-warning".to_owned())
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
                    Icon::new(IconName::Warning)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(Label::new(EDIT_WARNING_TITLE).size(LabelSize::Small))
                    .child(
                        Label::new(EDIT_WARNING)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "dismiss-history-edit-warning".to_owned())
                    .child(
                        Button::new("dismiss-history-edit-warning", "Don't show this again")
                            .size(ButtonSize::Compact)
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_edit_warning(cx))),
                    ),
            )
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
                        |this, (project, branch)| this.child(checkout_chip(project, branch)),
                    )
                    .children(self.render_attached_projects(cx))
                    // "Add Project to Thread" (#150) also applies to a thread without a project.
                    .child(self.render_add_project_button()),
            )
            .child(
                h_flex()
                    .gap_2p5()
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

    /// The composer bar's button of the thread's running terminals, with their menu: "Running
    /// Terminals", each with "Bring Inline" or "Scroll to Terminal" and "Stop Process", and
    /// "Stop All Terminals". Without a running terminal, the bar has no button.
    fn render_terminals_button(&self, cx: &Context<Self>) -> AnyElement {
        let running = self.terminals.read(cx).running(cx);
        if running.is_empty() {
            return gpui::Empty.into_any_element();
        }
        let button = Button::new("background-terminals-button", running.len().to_string())
            .start_icon(Icon::new(IconName::Terminal).size(IconSize::Small))
            .size(ButtonSize::Compact);
        let view = cx.entity().downgrade();
        let terminals = self.terminals.downgrade();
        div()
            .debug_selector(|| "background-terminals-button".to_owned())
            .child(
                PopoverMenu::new("background-terminals-popover")
                    .anchor(gpui::Anchor::BottomRight)
                    .attach(gpui::Anchor::TopRight)
                    .with_handle(self.terminal_menu.clone())
                    .menu(move |window, cx| {
                        let running = terminals.upgrade()?.read(cx).running(cx);
                        (!running.is_empty())
                            .then(|| Self::build_terminal_menu(&running, &view, window, cx))
                    })
                    .trigger_with_tooltip(button, ui::Tooltip::text("Background Terminals")),
            )
            .into_any_element()
    }

    fn build_terminal_menu(
        running: &[trama_runtime::TerminalInfo],
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<ContextMenu> {
        ContextMenu::build(window, cx, |mut menu, _, _| {
            menu = menu.header(RUNNING_TERMINALS);
            for info in running {
                let id = info.id;
                let dir = info.dir.file_name().unwrap_or_default().to_string_lossy();
                let title = format!("{} — {dir}", info.title);
                menu = menu.custom_row(move |_, _| {
                    h_flex()
                        .debug_selector(move || format!("background-terminal-{id}"))
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Terminal)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(
                            Label::new(title.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .into_any_element()
                });
                let (action, label) = if info.background {
                    ("bring-inline", "Bring Inline")
                } else {
                    ("scroll-to-terminal", "Scroll to Terminal")
                };
                let background = info.background;
                let thread_view = view.clone();
                menu = menu.custom_entry(
                    move |_, _| Self::terminal_menu_label(format!("{action}-{id}"), label),
                    move |window, cx| {
                        thread_view
                            .update(cx, |this, cx| {
                                if background {
                                    this.bring_terminal_inline(id, window, cx);
                                } else {
                                    this.focus_terminal(id, window, cx);
                                }
                            })
                            .ok();
                    },
                );
                let thread_view = view.clone();
                menu = menu.custom_entry(
                    move |_, _| {
                        Self::terminal_menu_label(format!("stop-process-{id}"), "Stop Process")
                    },
                    move |_, cx| {
                        thread_view
                            .update(cx, |this, cx| this.stop_terminal(id, cx))
                            .ok();
                    },
                );
            }
            let view = view.clone();
            menu.separator().custom_entry(
                |_, _| {
                    Self::terminal_menu_label("stop-all-terminals".to_owned(), "Stop All Terminals")
                },
                move |_, cx| {
                    view.update(cx, Self::stop_all_terminals).ok();
                },
            )
        })
    }

    fn terminal_menu_label(selector: String, label: &'static str) -> AnyElement {
        div()
            .debug_selector(move || selector)
            .child(Label::new(label).size(LabelSize::Small))
            .into_any_element()
    }

    fn render_send_button(&self, running: bool, can_send: bool, cx: &Context<Self>) -> AnyElement {
        if running {
            return div()
                .debug_selector(|| "stop-button".to_owned())
                .child(
                    IconButton::new("send-stop-button", IconName::Stop)
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Error)
                        .tooltip(ui::Tooltip::text("Stop Generation"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
                .into_any_element();
        }
        let send_color = if can_send {
            style::SEND_ENABLED
        } else {
            style::SEND_DISABLED
        };
        div()
            .id("send-button-area")
            .debug_selector(move || {
                format!(
                    "send-button-{}",
                    if can_send { "enabled" } else { "disabled" }
                )
            })
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.toggle_send_menu(cx)),
            )
            .child(
                IconButton::new("send-stop-button", IconName::Send)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Custom(color(send_color)))
                    .disabled(!can_send)
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
            .when(self.send_menu_open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(gpui::Anchor::BottomRight)
                        .child(self.render_send_menu(cx)),
                ))
            })
            .into_any_element()
    }

    fn render_send_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let option = |id: &'static str, label: &'static str, value: bool, checked: bool| {
            h_flex()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .py_0p5()
                .gap_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(|this| this.bg(color(style::ROW_HOVER)))
                .child(div().w(px(14.)).when(checked, |this| {
                    this.child(Icon::new(IconName::Check).size(IconSize::XSmall))
                }))
                .child(Label::new(label).size(LabelSize::Small))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_send_with_modifier(value, window, cx);
                }))
        };
        v_flex()
            .id("send-shortcut-menu")
            .debug_selector(|| "send-shortcut-menu".to_owned())
            .mb_1()
            .p_1()
            .min_w(px(160.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.send_menu_open = false;
                cx.notify();
            }))
            .child(
                div().px_2().py_0p5().child(
                    Label::new("Send Messages With")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
            )
            .child(option(
                "send-with-modifier",
                modifier_label(),
                true,
                self.send_with_modifier,
            ))
            .child(option(
                "send-with-enter",
                "↩",
                false,
                !self.send_with_modifier,
            ))
            .child(div().my_0p5().h_px().bg(color(style::BORDER_VARIANT)))
            .child(
                h_flex()
                    .id("send-to-fork")
                    .debug_selector(|| "send-to-fork".to_owned())
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .justify_between()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(14.)))
                            .child(Label::new("Send to Fork").size(LabelSize::Small)),
                    )
                    .child(
                        Label::new(composer_settings::fork_label(self.send_with_modifier))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.send_to_fork(window, cx))),
            )
    }

    /// The transcript's menu and the note of a new highlight, over the view.
    fn with_overlays(&self, view: Div, cx: &Context<Self>) -> Div {
        view.when_some(
            self.thread_menu.as_ref().map(|menu| menu.position),
            |this, position| {
                this.child(deferred(
                    anchored()
                        .position(position)
                        .child(self.render_thread_menu(cx)),
                ))
            },
        )
        .when_some(self.pending_note.as_ref(), |this, pending| {
            this.child(deferred(
                anchored()
                    .position(pending.position)
                    .child(Self::render_highlight_note(pending, cx)),
            ))
        })
    }

    /// The card where the person types the note of a new highlight: ↩ keeps it, ⎋ drops it.
    fn render_highlight_note(pending: &PendingNote, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .id("highlight-note")
            .debug_selector(|| "highlight-note".to_owned())
            .key_context(HIGHLIGHT_NOTE_CONTEXT)
            .on_action(cx.listener(|this, _: &::menu::Confirm, window, cx| {
                this.confirm_highlight_note(window, cx);
            }))
            .on_action(cx.listener(|this, _: &::menu::Cancel, window, cx| {
                this.cancel_highlight_note(window, cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.cancel_highlight_note(window, cx);
            }))
            .w(px(280.))
            .p_2()
            .gap_1p5()
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                Label::new(pending.highlight.excerpt.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            )
            .child(
                div()
                    .debug_selector(|| "highlight-note-editor".to_owned())
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .child(pending.editor.clone()),
            )
    }

    fn render_thread_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let item = |id: &'static str, label: &'static str, description: Option<&'static str>| {
            v_flex()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .hover(|this| this.bg(color(style::ROW_HOVER)))
                .child(Label::new(label).size(LabelSize::Small))
                .when_some(description, |this, description| {
                    this.child(
                        Label::new(description)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                })
        };
        let target = self.thread_menu.as_ref().and_then(|menu| menu.target);
        let link = self.thread_menu.as_ref().and_then(|menu| menu.link.clone());
        let highlights = self.thread_menu_highlights();
        v_flex()
            .id("thread-menu")
            .debug_selector(|| "thread-menu".to_owned())
            .p_1()
            .min_w(px(200.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.thread_menu = None;
                cx.notify();
            }))
            .when_some(link, |menu, link| {
                menu.child(
                    item("thread-menu-open-link", "Open Link", None).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.thread_menu = None;
                            this.open_link_target(&link, cx);
                            cx.notify();
                        },
                    )),
                )
            })
            .when(highlights, |menu| {
                menu.child(
                    item(
                        "thread-menu-highlight-selection",
                        "Highlight Selection",
                        None,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.highlight_selection(window, cx);
                    })),
                )
                .child(
                    item(
                        "thread-menu-highlight-selection-with-note",
                        "Highlight Selection With Note",
                        None,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.highlight_selection_with_note(window, cx);
                    })),
                )
            })
            .when(target.is_some(), |menu| {
                menu.child(
                    item("thread-menu-fork-thread", "Fork Thread", None).on_click(
                        cx.listener(|this, _, window, cx| this.fork_selected(window, cx)),
                    ),
                )
            })
            .when(self.store.read(cx).can_start_review(), |menu| {
                menu.child(
                    item(
                        "thread-menu-start-review",
                        "Start Review",
                        Some(START_REVIEW_DESCRIPTION),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.start_review(window, cx))),
                )
            })
            .child(
                item(
                    "thread-menu-create-inline-terminal",
                    "Create Inline Terminal",
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_terminal(cx))),
            )
    }
}

/// The tint of a highlighted excerpt in the transcript.
fn highlighted_style() -> HighlightStyle {
    HighlightStyle {
        background_color: Some(color(style::HIGHLIGHT_BACKGROUND)),
        ..HighlightStyle::default()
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

/// The transcript before the prompt at `range`, less the line break the excerpts put between them.
fn before<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    text.get(..range.start.saturating_sub(1))
        .unwrap_or_default()
}

/// The transcript after the prompt at `range`, less the line break the excerpts put between them.
fn after<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    text.get(range.end + 1..).unwrap_or_default()
}

/// Whether the keystroke types or deletes text, as one that starts the edit of a prompt.
fn edits_text(event: &KeystrokeEvent) -> bool {
    let keystroke = &event.keystroke;
    let modifiers = &keystroke.modifiers;
    if modifiers.platform || modifiers.control || modifiers.function {
        return false;
    }
    keystroke.key_char.is_some() || matches!(keystroke.key.as_str(), "backspace" | "delete")
}

/// Whether the keystroke types the `!` that opens a shell at the start of a composer line.
fn opens_shell(event: &KeystrokeEvent) -> bool {
    event.keystroke.key_char.as_deref() == Some("!")
}

fn image_source(line: &str) -> &str {
    line.rsplit_once("](")
        .map_or("", |(_, source)| source.trim_end_matches(')'))
}

enum BlockKind {
    Avatar,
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
    /// An inline terminal of the thread (#146).
    Terminal(Entity<InlineTerminal>),
}

/// A drawn diagram or formula as the transcript shows it.
#[derive(Clone)]
struct ShownDrawing {
    kind: DrawingKind,
    image: Arc<gpui::RenderImage>,
    /// Whether a diagram shows its source, under the "Source" tab.
    showing_source: bool,
    source: String,
    source_occurrence: usize,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    occurrence: usize,
    view: WeakEntity<ThreadView>,
}

impl ShownDrawing {
    /// The debug selector of its image: the first of a kind is plain, the next ones are numbered.
    fn selector(&self, name: &str) -> String {
        if self.occurrence == 0 {
            name.to_owned()
        } else {
            format!("{name}-{}", self.occurrence + 1)
        }
    }
}

/// The diagrams and formulas the preview shows drawn.
fn drawing_keys(text: &str, plan: &Preview) -> HashSet<DrawingKey> {
    let diagrams = plan
        .code_blocks
        .iter()
        .filter(|block| drawing::is_mermaid(&block.language))
        .map(|block| DrawingKey {
            kind: DrawingKind::Mermaid,
            source: text[block.code.clone()].to_owned(),
        });
    let formulas = plan.formulas.iter().map(|formula| DrawingKey {
        kind: DrawingKind::Math,
        source: text[formula.formula.clone()].to_owned(),
    });
    diagrams.chain(formulas).collect()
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
    // Vim takes the composer when Vim mode is on (#154), as in Zed's agent composer.
    editor.set_use_modal_editing(true);
    editor.set_show_gutter(false, cx);
    editor.set_show_line_numbers(false, cx);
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
) -> Vec<CustomBlockId> {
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
    let properties = blocks
        .into_iter()
        .map(|(range, kind)| block_properties(anchors(&range), kind))
        .collect::<Vec<_>>();
    editor.insert_blocks(properties, None, cx)
}

fn block_properties(
    range: Range<editor::Anchor>,
    kind: BlockKind,
) -> BlockProperties<editor::Anchor> {
    let replace = BlockPlacement::Replace(range.start..=range.end);
    let (placement, height, render): (_, _, editor::display_map::RenderBlock) = match kind {
        BlockKind::Avatar => (
            BlockPlacement::Above(range.start),
            Block::Avatar.rows(),
            Arc::new(render_avatar),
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
            let rows = match (folded || image.is_none(), thumbnail) {
                (true, _) => 0,
                (false, true) => THUMBNAIL_ROWS,
                (false, false) => IMAGE_ROWS,
            };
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
        BlockKind::Terminal(terminal) => (
            BlockPlacement::Below(range.start),
            TERMINAL_BLOCK_ROWS,
            Arc::new(move |cx: &mut BlockContext| render_terminal(&terminal, cx)),
        ),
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
        height: Some(height),
        style: BlockStyle::Fixed,
        render,
        priority: 0,
    }
}

fn render_terminal(terminal: &Entity<InlineTerminal>, cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    // A fixed block takes its content's width; the terminal takes the transcript's.
    div()
        .w(cx.max_width)
        .h_full()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 4.)
        .child(div().size_full().child(terminal.clone()))
        .into_any_element()
}

fn render_avatar(cx: &mut BlockContext) -> AnyElement {
    div()
        .pl(cx.margins.gutter.full_width())
        .pt_1()
        .child(
            div()
                .size(px(24.))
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
                ),
        )
        .into_any_element()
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

/// An image line as the view shows it.
struct ShownImage {
    image: Option<Arc<Image>>,
    folded: bool,
    /// The rows below the label the image takes: the thumbnail's or the full image's.
    rows: u8,
    source: SharedString,
    occurrence: usize,
}

fn render_image(
    shown: &ShownImage,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let view = view.clone();
    let source = shown.source.clone();
    let occurrence = shown.occurrence;
    let thumbnail = shown.rows == THUMBNAIL_ROWS;
    v_flex()
        .pl(cx.margins.gutter.full_width())
        .child(
            h_flex()
                .id(ElementId::Name(
                    format!("image-toggle-{source}-{occurrence}").into(),
                ))
                .debug_selector(move || {
                    if occurrence == 0 {
                        "image-toggle".to_owned()
                    } else {
                        format!("image-toggle-{}", occurrence + 1)
                    }
                })
                .gap_1()
                .cursor_pointer()
                .child(Label::new("image").color(Color::Muted))
                .child(
                    Icon::new(if shown.folded {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
                )
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.toggle_image_occurrence(&source, occurrence, window, cx);
                    })
                    .ok();
                }),
        )
        .when_some(
            shown.image.clone().filter(|_| shown.rows > 0),
            |this, image| {
                let height = f32::from(cx.line_height).mul_add(f32::from(shown.rows), -8.0);
                let width = if thumbnail {
                    THUMBNAIL_WIDTH
                } else {
                    IMAGE_WIDTH
                };
                this.child(
                    img(image)
                        .debug_selector(move || {
                            let name = if thumbnail {
                                "image-thumbnail"
                            } else {
                                "pasted-image"
                            };
                            if occurrence == 0 {
                                name.to_owned()
                            } else {
                                format!("{name}-{}", occurrence + 1)
                            }
                        })
                        .mt_2()
                        .max_w(px(width))
                        .h(px(height))
                        .rounded_md(),
                )
            },
        )
        .into_any_element()
}

/// A notice of the turn for the person, such as images its model did not read.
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

/// The source of the line of an asset of the thread.
fn asset_source(asset: &str) -> String {
    format!("{}{asset}", composer::ASSET_SCHEME)
}

/// The bytes and format of a file that is an image the models read, from its extension.
fn image_file(path: &Path) -> Option<(Vec<u8>, ImageFormat)> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let format = composer::media_type(&name).and_then(ImageFormat::from_mime_type)?;
    match std::fs::read(path) {
        Ok(bytes) => Some((bytes, format)),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "a dropped image could not be read");
            None
        }
    }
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

/// What the thread says when the person pastes an image of a type the models do not read.
pub const UNSUPPORTED_IMAGE: &str = "Only PNG, JPEG, GIF and WebP images can be sent to the agent.";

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

/// A drawn diagram or formula. A diagram has the reference's "Preview" and "Source" tabs.
fn render_drawing(shown: &ShownDrawing, cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    let gutter = cx.margins.gutter.full_width();
    let right = cx.window.rem_size();
    let tab = |label: &'static str, source: bool| {
        let view = shown.view.clone();
        let diagram = shown.source.clone();
        let occurrence = shown.source_occurrence;
        let selected = shown.showing_source == source;
        let name = if source {
            "mermaid-source-tab"
        } else {
            "mermaid-preview-tab"
        };
        div()
            .debug_selector({
                let selector = shown.selector(name);
                move || selector
            })
            .child(
                Button::new(
                    ElementId::Name(format!("{name}-{}", shown.occurrence).into()),
                    label,
                )
                .label_size(LabelSize::Small)
                .size(ButtonSize::Compact)
                .toggle_state(selected)
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.show_drawing_occurrence_source(
                            &diagram, occurrence, source, window, cx,
                        );
                    })
                    .ok();
                }),
            )
    };
    let body = if shown.showing_source {
        div()
            .debug_selector({
                let selector = shown.selector("mermaid-source");
                move || selector
            })
            .w_full()
            .flex_1()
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
            .child(StyledText::new(shown.source.clone()).with_highlights(shown.highlights.clone()))
            .into_any_element()
    } else {
        let size = drawing::display_size(&shown.image, (cx.max_width - gutter - right).max(px(1.)));
        let name = match shown.kind {
            DrawingKind::Mermaid => "mermaid-diagram",
            DrawingKind::Math => "math-formula",
        };
        img(shown.image.clone())
            .debug_selector({
                let selector = shown.selector(name);
                move || selector
            })
            .w(size.width)
            .h(size.height)
            .into_any_element()
    };
    v_flex()
        .pl(gutter)
        .pr(right)
        .when(shown.kind == DrawingKind::Mermaid, |this| {
            this.child(
                h_flex()
                    .h(line_height)
                    .gap_0p5()
                    .child(tab("Preview", false))
                    .child(tab("Source", true)),
            )
        })
        .child(div().py(line_height / 4.).child(body))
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
        Block::Avatar => render_avatar(cx),
        Block::Fold {
            key, label, open, ..
        } => render_fold(key, label, *open, view, cx),
        Block::Action(action) => render_action(action, cx),
        Block::Queue(messages) => render_queue(messages, cx),
        Block::Request(card) => render_request(card, view, form, cx),
        Block::Land(report) => render_land_result(report, cx),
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

fn render_action(action: &Action, cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    let selector = format!("action-{}", action.id);
    if action.kind != ActionKind::Command {
        let verb = match action.kind {
            ActionKind::Read => "Read",
            ActionKind::Edit => "Edited",
            ActionKind::Search => "Searched",
            ActionKind::List => "Listed",
            ActionKind::Command | ActionKind::Other => action.tool.as_str(),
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
                .border_color(color(style::BORDER))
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
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_color(color(style::TEXT_MUTED))
                                .whitespace_nowrap()
                                .child(action.title.clone()),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        ),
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
        context.add(if self.send_with_modifier {
            SEND_WITH_MODIFIER_CONTEXT
        } else {
            SEND_WITH_ENTER_CONTEXT
        });
        if self.picker_takes_keys(cx) {
            context.add(prefixes::PICKER_CONTEXT);
        }
        let view = Self::with_selector_actions(Self::with_picker_actions(v_flex(), cx), cx)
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
            .on_action(cx.listener(|this, _: &OpenInteractiveShell, _, cx| this.open_terminal(cx)))
            .on_action(cx.listener(|this, _: &AddProject, window, cx| {
                this.toggle_add_project_menu(window, cx);
            }))
            .on_action(cx.listener(|this, _: &HighlightSelection, window, cx| {
                this.highlight_selection(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &HighlightSelectionWithNote, window, cx| {
                    this.highlight_selection_with_note(window, cx);
                }),
            )
            .capture_action(cx.listener(Self::paste))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_paths(paths.paths(), window, cx);
            }))
            .size_full()
            .bg(color(style::CONTENT_BACKGROUND))
            .text_color(color(style::TEXT))
            .font_family(PROSE_FONT)
            .child(self.render_transcript(cx))
            .when(self.shows_fork_introduction(cx), |this| {
                this.child(Self::render_fork_introduction(cx))
            })
            .when(self.shows_edit_warning(cx), |this| {
                this.child(Self::render_edit_warning(cx))
            })
            .when_some(self.store.read(cx).usage_limit(), |this, resume_at| {
                let at = crate::attention::time_of_day(resume_at);
                this.child(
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
                        ),
                )
            })
            .when_some(
                self.store.read(cx).notice().map(str::to_owned),
                |this, notice| this.child(render_notice(notice)),
            )
            .when_some(
                self.terminals.read(cx).error().map(str::to_owned),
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
            .child(self.render_bar(cx));
        self.with_overlays(view, cx)
    }
}
