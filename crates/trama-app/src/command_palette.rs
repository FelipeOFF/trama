//! The command palette (#178), as the reference's `delta::command_palette`.
//!
//! One search over the threads, the app's commands and the files of the open thread's checkout,
//! with quick actions and a mode that asks Trama how to do something.
//!
//! ⌘K, ⌃K, ⇧⌘P and the sidebar's magnifying glass open and close it. The tabs, or ⌘1 to ⌘4, choose
//! what it searches. With nothing typed it shows the recent files, the quick actions and the
//! recent threads; typing filters them by the fuzzy search. ⇥ or ⌘0 switches to the Ask mode,
//! whose question the auxiliary model answers inside the palette, with the commands it names.
//! ↑ and ↓ move the selection, ↩ runs the selected item and ⎋ closes the palette.

pub mod rows;

use std::path::PathBuf;
use std::sync::Arc;

use editor::{Editor, EditorEvent};
use gpui::{
    Action, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle,
    Subscription, Task, Window,
};
use trama_core::{ThreadId, Timestamp};
use trama_runtime::{NO_MODEL_AVAILABLE, PaletteAnswer, PaletteCommand};
use ui::prelude::*;

use crate::host::Host;
use crate::style::{self, color};
use crate::{
    AddProject, ArchiveThread, FocusNextControl, FocusPreviousControl, NewEmptyThread, NewThread,
    OpenInteractiveShell, OpenKeymap, OpenProject, OpenSettings, Quit, ResetForkIntroduction,
    SearchAllPaletteItems, SearchPaletteCommands, SearchPaletteFiles, SearchPaletteThreads,
    SendMessageToFork, ToggleHighlightsPanel, ToggleInbox, TogglePaletteAskMode,
    ToggleRightSidebar, ToggleSidebar, ToggleThreadHistory,
};

pub use rows::{Row, Sources, day_label, rows};

/// The key context of the palette.
pub const KEY_CONTEXT: &str = "CommandPalette";
/// The text of the search field, as the reference.
pub const SEARCH_PLACEHOLDER: &str = "Search…";
/// The text of the field in the Ask mode.
pub const ASK_PLACEHOLDER: &str = "Ask about Trama…";
/// What the Ask mode says before the question.
pub const ASK_HINT: &str = "Ask how to do something in Trama, then press enter.";
/// What the Ask mode says while the model answers.
pub const THINKING: &str = "Thinking…";
/// The button that leaves the answer for the search.
pub const BACK_TO_SEARCH: &str = "Back to Search";
/// The button of the Ask mode, beside the search field.
pub const ASK_TRAMA: &str = "Ask Trama";
/// The section of the commands an answer names.
pub const SUGGESTED_COMMANDS: &str = "Suggested Commands";

/// How many files a search lists, at most.
const FILE_RESULTS: usize = 30;
/// The palette's width.
pub const WIDTH: f32 = 440.;

/// What the palette searches: every kind of item, or one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    Threads,
    Commands,
    Files,
}

impl Scope {
    pub const ALL: [Self; 4] = [Self::All, Self::Threads, Self::Commands, Self::Files];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Threads => "Threads",
            Self::Commands => "Commands",
            Self::Files => "Files",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Threads => "threads",
            Self::Commands => "commands",
            Self::Files => "files",
        }
    }

    fn action(self) -> Box<dyn Action> {
        match self {
            Self::All => Box::new(SearchAllPaletteItems),
            Self::Threads => Box::new(SearchPaletteThreads),
            Self::Commands => Box::new(SearchPaletteCommands),
            Self::Files => Box::new(SearchPaletteFiles),
        }
    }
}

/// A thread the palette lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: ThreadId,
    pub title: String,
    /// Its project; none for a thread without a project.
    pub project: Option<String>,
    /// When it last received a prompt, or when it was created if it has no prompt yet.
    pub active_at: Timestamp,
}

/// A file of a checkout the palette lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// The checkout's folder.
    pub root: PathBuf,
    /// The path in the checkout, with `/`.
    pub path: String,
}

impl File {
    /// The file's name.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The muted folder after the name, from the checkout's folder, as "cortex/.planning/".
    pub fn folder(&self) -> String {
        let root = self
            .root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        match self.path.rsplit_once('/') {
            Some((dir, _)) => format!("{root}/{dir}/"),
            None => format!("{root}/"),
        }
    }
}

/// A command of the app the palette lists, with the action it runs.
pub struct Command {
    pub label: &'static str,
    pub action: Box<dyn Action>,
    /// Its key binding, as text, for the Ask request.
    pub keys: Option<String>,
    /// Whether it is one of the quick actions of the empty palette.
    pub quick: bool,
}

impl Command {
    /// The command's id, as the Ask request names it: the action's name.
    pub fn id(&self) -> &'static str {
        self.action.name()
    }
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Command")
            .field("label", &self.label)
            .field("id", &self.id())
            .finish_non_exhaustive()
    }
}

/// The app's commands the palette lists, with human labels as the reference's table.
///
/// The quick actions come first, as the empty palette shows them ("Share Thread" needs an
/// account, L14), then the others. The commands of the open thread show only while one is open.
/// `keys` gives a command's key binding as text, for the Ask request.
pub fn commands(thread_open: bool, keys: impl Fn(&dyn Action) -> Option<String>) -> Vec<Command> {
    let listed: [(&'static str, Box<dyn Action>, bool, bool); 17] = [
        ("New Thread", Box::new(NewThread), true, false),
        ("Add Project", Box::new(OpenProject), true, false),
        ("Archive Thread", Box::new(ArchiveThread), true, true),
        (
            "New Thread Without Project",
            Box::new(NewEmptyThread),
            false,
            false,
        ),
        ("Add Project to Thread", Box::new(AddProject), false, true),
        (
            "Send Message to Fork",
            Box::new(SendMessageToFork),
            false,
            true,
        ),
        (
            "Create Inline Terminal",
            Box::new(OpenInteractiveShell),
            false,
            true,
        ),
        ("Toggle Sidebar", Box::new(ToggleSidebar), false, false),
        (
            "Toggle Thread History",
            Box::new(ToggleThreadHistory),
            false,
            false,
        ),
        (
            "Toggle Right-Side Drawer",
            Box::new(ToggleRightSidebar),
            false,
            false,
        ),
        (
            "Toggle Highlights Panel",
            Box::new(ToggleHighlightsPanel),
            false,
            false,
        ),
        ("Toggle Inbox", Box::new(ToggleInbox), false, false),
        (
            "Reset Fork Introduction",
            Box::new(ResetForkIntroduction),
            false,
            false,
        ),
        ("Open Settings", Box::new(OpenSettings), false, false),
        (
            "Open Settings File",
            Box::new(crate::OpenSettingsFile),
            false,
            false,
        ),
        ("View Keymap", Box::new(OpenKeymap), false, false),
        ("Quit Trama", Box::new(Quit), false, false),
    ];
    listed
        .into_iter()
        .filter(|(_, _, _, needs_thread)| thread_open || !needs_thread)
        .map(|(label, action, quick, _)| Command {
            label,
            keys: keys(action.as_ref()),
            action,
            quick,
        })
        .collect()
}

/// Whether the command acts on the open thread's view, which takes the focus before it runs.
pub fn acts_on_thread_view(action: &dyn Action) -> bool {
    action.partial_eq(&AddProject)
        || action.partial_eq(&OpenInteractiveShell)
        || action.partial_eq(&SendMessageToFork)
}

/// What the palette was opened with.
#[derive(Debug)]
pub struct Contents {
    pub threads: Vec<Thread>,
    pub commands: Vec<Command>,
    /// The files opened from the window, the last first.
    pub recent_files: Vec<File>,
    /// The open thread, whose checkout the files come from and whose model answers.
    pub thread: Option<ThreadId>,
    /// The model chosen in the open thread's composer, which answers the Ask mode (L88).
    pub model: Option<trama_runtime::ModelSpec>,
}

/// What the person chose in the palette, which the window carries out after closing it.
#[derive(Debug)]
pub enum PaletteEvent {
    Dismissed,
    OpenThread(ThreadId),
    OpenFile(File),
    Run(Box<dyn Action>),
}

/// The Ask mode's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Waiting for the question.
    Question,
    Thinking,
    Answered(PaletteAnswer),
    Failed(String),
}

/// The palette.
pub struct CommandPalette {
    host: Arc<Host>,
    editor: Entity<Editor>,
    scope: Scope,
    ask: Option<Ask>,
    contents: Contents,
    /// The files found for the query, and the query.
    files: Vec<File>,
    files_query: Option<String>,
    rows: Vec<Row>,
    selected: Option<usize>,
    scroll: ScrollHandle,
    now: jiff::Zoned,
    search: Option<Task<()>>,
    asking: Option<(String, Task<()>)>,
    provider_warning_focus: FocusHandle,
    _query: Subscription,
}

impl std::fmt::Debug for CommandPalette {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandPalette")
            .field("scope", &self.scope)
            .field("ask", &self.ask)
            .field("rows", &self.rows)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl Focusable for CommandPalette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl CommandPalette {
    /// The palette with the contents, its field focused and nothing typed.
    pub fn new(
        host: Arc<Host>,
        contents: Contents,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(SEARCH_PLACEHOLDER, window, cx);
            editor
        });
        window.focus(&editor.focus_handle(cx), cx);
        let query = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                this.clear_edited_question(cx);
                this.refresh(cx);
            }
        });
        let now = host.runtime().local_now();
        let mut this = Self {
            host,
            editor,
            scope: Scope::All,
            ask: None,
            contents,
            files: Vec::new(),
            files_query: None,
            rows: Vec::new(),
            selected: None,
            scroll: ScrollHandle::new(),
            now,
            search: None,
            asking: None,
            provider_warning_focus: cx.focus_handle(),
            _query: query,
        };
        this.refresh(cx);
        this
    }

    pub const fn scope(&self) -> Scope {
        self.scope
    }

    /// The Ask mode's state, when the palette is in it.
    pub const fn ask(&self) -> Option<&Ask> {
        self.ask.as_ref()
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// What the row shows as its main text, for the tests and the screenshots.
    pub fn row_label(&self, row: &Row) -> String {
        match *row {
            Row::Header(title) => title.to_owned(),
            Row::Thread(index) => self.contents.threads[index].title.clone(),
            Row::Command(index) => self.contents.commands[index].label.to_owned(),
            Row::File(index) => self.file(index).path.clone(),
            Row::Empty(text) => text.to_owned(),
        }
    }

    fn file(&self, index: usize) -> &File {
        rows::file(&self.contents, &self.files, index)
    }

    fn query(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx).trim().to_owned()
    }

    /// Types the text in the field, in place of what was there.
    pub fn set_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_text(text, window, cx));
    }

    /// Chooses what the palette searches (⌘1 to ⌘4), leaving the Ask mode.
    pub fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.scope = scope;
        if self.ask.is_some() {
            self.set_ask(false, window, cx);
        }
        self.refresh(cx);
    }

    /// Enters the Ask mode, or goes back to the search (⇥, ⌘0, "Back to Search").
    pub fn toggle_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ask = self.ask.is_none();
        self.set_ask(ask, window, cx);
        self.refresh(cx);
    }

    fn set_ask(&mut self, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.ask = ask.then_some(Ask::Question);
        self.asking = None;
        let placeholder = if ask {
            ASK_PLACEHOLDER
        } else {
            SEARCH_PLACEHOLDER
        };
        self.editor.update(cx, |editor, cx| {
            editor.set_placeholder_text(placeholder, window, cx);
        });
    }

    fn clear_edited_question(&mut self, cx: &App) {
        if self
            .asking
            .as_ref()
            .is_some_and(|(asked, _)| *asked != self.query(cx))
        {
            self.ask = Some(Ask::Question);
            // The runtime request still records its usage when the UI discards its answer.
            self.asking = None;
        }
    }

    /// Lists the rows again for the query, scope and mode.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if self.ask.is_none() {
            self.search_files(&query, cx);
        }
        self.refresh_rows(&query, None, cx);
    }

    fn refresh_rows(&mut self, query: &str, selected: Option<Row>, cx: &mut Context<Self>) {
        let commands = match &self.ask {
            Some(Ask::Answered(answer)) => Some(answer.commands.as_slice()),
            Some(_) => Some(&[][..]),
            None => None,
        };
        self.rows = rows(&Sources {
            scope: self.scope,
            query,
            contents: &self.contents,
            files: self.files_for(query),
            answer: commands,
        });
        // The empty palette selects its first quick action, as the reference's print.
        let quick = if query.is_empty() && self.ask.is_none() && self.scope == Scope::All {
            self.rows
                .iter()
                .position(|row| matches!(row, Row::Command(_)))
        } else {
            None
        };
        self.selected = selected
            .and_then(|selected| self.rows.iter().position(|row| *row == selected))
            .or(quick)
            .or_else(|| self.rows.iter().position(Row::selectable));
        self.scroll.scroll_to_item(self.selected.unwrap_or(0));
        cx.notify();
    }

    fn files_for(&self, query: &str) -> &[File] {
        if self.files_query.as_deref() == Some(query) {
            &self.files
        } else {
            &[]
        }
    }

    /// Searches the open thread's checkout for the query, unless the last search was for it.
    fn search_files(&mut self, query: &str, cx: &Context<Self>) {
        let wanted = !query.is_empty() && matches!(self.scope, Scope::All | Scope::Files);
        let Some(thread) = self.contents.thread else {
            return;
        };
        if !wanted || self.files_query.as_deref() == Some(query) {
            return;
        }
        let runtime = self.host.runtime().clone();
        let searched = query.to_owned();
        let found = self.host.spawn(async move {
            let found = runtime
                .search_thread_file_paths(thread, &searched, FILE_RESULTS)
                .await?;
            Ok::<_, trama_runtime::RuntimeError>(
                found
                    .into_iter()
                    .map(|(root, path)| File { root, path })
                    .collect::<Vec<_>>(),
            )
        });
        let searched = query.to_owned();
        self.search = Some(cx.spawn(async move |this, cx| {
            let found = match found.await {
                Ok(Ok(found)) => found,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the palette could not search the files");
                    Vec::new()
                }
                Err(error) => {
                    tracing::warn!(%error, "the palette's file search stopped");
                    Vec::new()
                }
            };
            this.update(cx, |this, cx| {
                let query = this.query(cx);
                if this.ask.is_none() && query == searched {
                    let selected = this.selected.map(|row| this.rows[row]);
                    this.files = found;
                    this.files_query = Some(searched);
                    this.refresh_rows(&query, selected, cx);
                }
            })
            .ok();
        }));
    }

    /// Moves the selection to the next item (↓) or the one before (↑).
    pub fn select_next(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.rows.len();
        let selectable = |row: &usize| self.rows[*row].selectable();
        let next = match (self.selected, forward) {
            (Some(row), true) => (row + 1..count).find(selectable),
            (Some(row), false) => (0..row).rev().find(selectable),
            (None, _) => (0..count).find(selectable),
        };
        if let Some(row) = next {
            self.selected = Some(row);
            self.scroll.scroll_to_item(row);
            cx.notify();
        }
    }

    /// Runs the selected item, or asks the question in the Ask mode (↩).
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        self.clear_edited_question(cx);
        if matches!(self.ask, Some(Ask::Question | Ask::Failed(_))) {
            self.submit_ask(cx);
            return;
        }
        if let Some(row) = self.selected {
            self.choose(row, cx);
        }
    }

    fn choose(&self, row: usize, cx: &mut Context<Self>) {
        let event = match self.rows.get(row) {
            Some(Row::Thread(index)) => PaletteEvent::OpenThread(self.contents.threads[*index].id),
            Some(Row::Command(index)) => {
                PaletteEvent::Run(self.contents.commands[*index].action.boxed_clone())
            }
            Some(Row::File(index)) => PaletteEvent::OpenFile(self.file(*index).clone()),
            _ => return,
        };
        cx.emit(event);
    }

    /// Sends the question to the model; the answer shows in the palette.
    fn submit_ask(&mut self, cx: &mut Context<Self>) {
        let question = self.query(cx);
        if question.is_empty() {
            return;
        }
        let manifest: Vec<PaletteCommand> = self
            .contents
            .commands
            .iter()
            .map(|command| PaletteCommand {
                id: command.id().to_owned(),
                label: command.label.to_owned(),
                keybinding: command.keys.clone(),
            })
            .collect();
        let runtime = self.host.runtime().clone();
        let thread = self.contents.thread;
        let model = self.contents.model.clone();
        let answered = {
            let question = question.clone();
            self.host.spawn(async move {
                runtime
                    .ask_palette(thread, model.as_ref(), &question, &manifest)
                    .await
            })
        };
        self.ask = Some(Ask::Thinking);
        self.refresh(cx);
        let task = cx.spawn(async move |this, cx| {
            let state = match answered.await {
                Ok(Ok(answer)) => Ask::Answered(answer),
                Ok(Err(error)) => Ask::Failed(error.to_string()),
                Err(error) => Ask::Failed(error.to_string()),
            };
            this.update(cx, |this, cx| {
                if this.ask == Some(Ask::Thinking) {
                    this.ask = Some(state);
                    this.refresh(cx);
                }
            })
            .ok();
        });
        self.asking = Some((question, task));
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let asking = self.ask.is_some();
        h_flex()
            .px_2()
            .py_1p5()
            .gap_2()
            .child(div().flex_1().min_w_0().child(self.editor.clone()).when(
                self.missing_model(),
                |this| {
                    this.key_context("PaletteMissingModel")
                        .on_action(cx.listener(|this, _: &FocusNextControl, window, cx| {
                            window.focus(&this.provider_warning_focus, cx);
                        }))
                },
            ))
            .child(
                h_flex()
                    .id("command-palette-ask")
                    .debug_selector(|| "command-palette-ask".to_owned())
                    .flex_none()
                    .px_1()
                    .gap_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(asking, |this| this.bg(color(style::ROW_SELECTED)))
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(
                        Label::new(ASK_TRAMA)
                            .size(LabelSize::Small)
                            .color(if asking { Color::Default } else { Color::Muted }),
                    )
                    .child(ui::KeyBinding::for_action(&TogglePaletteAskMode, cx).size(px(11.)))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.toggle_ask(window, cx);
                    })),
            )
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .px_2()
            .pb_1p5()
            .gap_1()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .children(Scope::ALL.map(|scope| {
                let active = self.scope == scope && self.ask.is_none();
                let selector = format!("command-palette-tab-{}", scope.name());
                h_flex()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector)
                    .px_1()
                    .gap_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(active, |this| this.bg(color(style::ROW_SELECTED)))
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(
                        Label::new(scope.label())
                            .size(LabelSize::XSmall)
                            .color(if active { Color::Default } else { Color::Muted }),
                    )
                    .child(ui::KeyBinding::for_action(scope.action().as_ref(), cx).size(px(10.)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_scope(scope, window, cx);
                    }))
            }))
    }

    fn render_ask(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let ask = self.ask.as_ref()?;
        let (text, color_of) = match ask {
            Ask::Question => (ASK_HINT.to_owned(), Color::Muted),
            Ask::Thinking => (THINKING.to_owned(), Color::Muted),
            Ask::Answered(answer) => (answer.text.clone(), Color::Default),
            Ask::Failed(reason) => (reason.clone(), Color::Error),
        };
        let answered = matches!(ask, Ask::Answered(_) | Ask::Failed(_));
        Some(
            v_flex()
                .px_3()
                .py_2()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| "command-palette-answer".to_owned())
                        .child(
                            div()
                                .id("command-palette-answer-text")
                                .when(self.missing_model(), |this| {
                                    this.cursor_pointer()
                                        .key_context("PaletteProviderWarning")
                                        .track_focus(&self.provider_warning_focus)
                                        .tab_stop(true)
                                        .role(gpui::Role::Button)
                                        .aria_label(NO_MODEL_AVAILABLE)
                                        .focus(|style| style.bg(color(style::ROW_SELECTED)))
                                        .debug_selector(|| {
                                            "command-palette-open-llm-providers".to_owned()
                                        })
                                        .on_action(cx.listener(|_, _: &menu::Confirm, _, cx| {
                                            cx.emit(PaletteEvent::Run(Box::new(OpenSettings)));
                                        }))
                                        .on_action(cx.listener(
                                            |this, _: &FocusPreviousControl, window, cx| {
                                                window.focus(&this.editor.focus_handle(cx), cx);
                                            },
                                        ))
                                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                            cx.emit(PaletteEvent::Run(Box::new(OpenSettings)));
                                        }))
                                })
                                .child(Label::new(text).size(LabelSize::Small).color(color_of)),
                        ),
                )
                .when(answered, |this| {
                    this.child(
                        div()
                            .id("command-palette-back")
                            .debug_selector(|| "command-palette-back".to_owned())
                            .cursor_pointer()
                            .child(
                                Label::new(BACK_TO_SEARCH)
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.toggle_ask(window, cx);
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn missing_model(&self) -> bool {
        matches!(self.ask.as_ref(), Some(Ask::Failed(reason)) if reason.contains(NO_MODEL_AVAILABLE))
    }

    fn render_row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let row = self.rows[index];
        let selected = self.selected == Some(index);
        let content = match row {
            Row::Header(title) => {
                return div()
                    .debug_selector(move || format!("command-palette-header-{title}"))
                    .px_2()
                    .pt_1p5()
                    .pb_0p5()
                    .child(
                        Label::new(title)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element();
            }
            Row::Empty(text) => {
                return div()
                    .debug_selector(|| "command-palette-empty".to_owned())
                    .px_2()
                    .py_2()
                    .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                    .into_any_element();
            }
            Row::Thread(thread) => self.render_thread(&self.contents.threads[thread]),
            Row::Command(command) => {
                let command = &self.contents.commands[command];
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(Label::new(command.label).size(LabelSize::Small))
                    .child(div().flex_1())
                    .child(ui::KeyBinding::for_action(command.action.as_ref(), cx).size(px(11.)))
                    .into_any_element()
            }
            Row::File(file) => {
                let file = self.file(file);
                h_flex()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::File)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(Label::new(file.name().to_owned()).size(LabelSize::Small))
                    .child(
                        Label::new(file.folder())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .truncate(),
                    )
                    .into_any_element()
            }
        };
        let selector = rows::selector(row, &self.contents, &self.files);
        div()
            .id(("command-palette-row", index))
            .debug_selector(move || selector)
            .px_2()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose(index, cx)))
            .child(content)
            .into_any_element()
    }

    fn render_thread(&self, thread: &Thread) -> AnyElement {
        let day = day_label(thread.active_at, &self.now);
        let detail = match &thread.project {
            Some(project) => format!("{project} · {day}"),
            None => day,
        };
        h_flex()
            .gap_1p5()
            .items_start()
            .child(
                div().pt_0p5().child(
                    Icon::new(IconName::Chat)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        Label::new(thread.title.clone())
                            .size(LabelSize::Small)
                            .truncate(),
                    )
                    .child(
                        Label::new(detail)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
            .into_any_element()
    }
}

impl Render for CommandPalette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<AnyElement> = (0..self.rows.len())
            .map(|row| self.render_row(row, cx))
            .collect();
        v_flex()
            .key_context(KEY_CONTEXT)
            .debug_selector(|| "command-palette".to_owned())
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| {
                this.select_next(true, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| {
                this.select_next(false, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| {
                cx.emit(PaletteEvent::Dismissed);
            }))
            .on_action(cx.listener(|this, _: &TogglePaletteAskMode, window, cx| {
                this.toggle_ask(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchAllPaletteItems, window, cx| {
                this.set_scope(Scope::All, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchPaletteThreads, window, cx| {
                this.set_scope(Scope::Threads, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchPaletteCommands, window, cx| {
                this.set_scope(Scope::Commands, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchPaletteFiles, window, cx| {
                this.set_scope(Scope::Files, window, cx);
            }))
            // On mouse up, so the magnifying glass's click sees the palette open and closes it.
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismissed)),
            )
            .w(px(WIDTH))
            .occlude()
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .text_color(color(style::TEXT))
            .shadow_md()
            .child(self.render_header(cx))
            .when(self.ask.is_none(), |this| this.child(self.render_tabs(cx)))
            .children(self.render_ask(cx))
            .child(
                v_flex()
                    .id("command-palette-rows")
                    .debug_selector(|| "command-palette-rows".to_owned())
                    .max_h(px(340.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p_1()
                    .children(rows),
            )
    }
}
