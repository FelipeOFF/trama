//! The composer's `@` and `/` pickers in the thread view (#147, L40), as the reference's mention
//! picker: they follow the word at the caret of the draft, list what it can complete, and take
//! the keys while they have items (`MentionPickerOpen`).
//!
//! `?` at the start of the draft is typed as it is: the reference's `AddressDraftToAgent` acts
//! only in a thread with its chat mode, where a draft can go to the other people instead of the
//! agent. A thread of Trama has no chat mode, so every draft already goes to the agent.

use std::ops::Range;

use gpui::{AnyElement, MouseButton, ScrollHandle, Task};
use trama_core::Attachment;
use trama_runtime::{documentation_mention, exact_file_mention, thread_mention};
use ui::prelude::*;

use super::ThreadView;
use super::block_render::flatten;
use crate::composer;
use crate::mention_picker::{
    self, Category, Command, Item, MATCH_LIMIT, Picker, ProjectChoice, SkillChoice, Sources,
    TerminalChoice, ThreadChoice, Token, Trigger, token_at,
};
use crate::style::{self, color};
use crate::thread_store::ThreadStoreEvent;
use crate::{
    MentionPickerCancel, MentionPickerConfirm, MentionPickerConfirmAndSend,
    MentionPickerDismissOnNav, MentionPickerInvoke, MentionPickerNext, MentionPickerPrev,
};

/// The key context of the view while a picker has items to choose from.
pub const PICKER_CONTEXT: &str = "MentionPickerOpen";

/// The width of the picker's card.
const PICKER_WIDTH: f32 = 440.0;
/// The tallest the picker's card grows, as the reference's popover: about 16 rows, then it scrolls.
const PICKER_MAX_HEIGHT: f32 = 392.0;
const SLASH_PICKER_MAX_HEIGHT: f32 = 320.0;

/// The view's picker: the one of the word at the caret, the word whose picker the person closed,
/// and what it reads for its items.
pub(super) struct PickerState {
    open: Option<Picker>,
    /// The start of a word whose picker the person closed, until the caret leaves it.
    dismissed: Option<usize>,
    scroll: ScrollHandle,
    file_search: Option<Task<()>>,
    /// The skills the person can invoke, read for the current picker.
    skills: Option<Vec<SkillChoice>>,
    skills_load: Option<Task<()>>,
    /// The threads the person can mention, read for the current picker.
    threads: Option<Vec<ThreadChoice>>,
    threads_load: Option<Task<()>>,
}

impl PickerState {
    pub(super) fn new() -> Self {
        Self {
            open: None,
            dismissed: None,
            scroll: ScrollHandle::new(),
            file_search: None,
            skills: None,
            skills_load: None,
            threads: None,
            threads_load: None,
        }
    }

    /// The open picker.
    pub(super) const fn open(&self) -> Option<&Picker> {
        self.open.as_ref()
    }

    /// Closes the picker as the caret leaves every `@` or `/` word.
    pub(super) fn close(&mut self) {
        self.open = None;
        self.dismissed = None;
        self.file_search = None;
    }

    /// Follows the word at the caret: the picker of the same word takes its new query, and
    /// another word opens a new picker. Whether the picker follows it, which it does not for the
    /// word whose picker the person closed.
    pub(super) fn follow(&mut self, token: Token) -> bool {
        if self.dismissed == Some(token.range.start) {
            return false;
        }
        self.dismissed = None;
        match &mut self.open {
            Some(picker)
                if picker.token.range.start == token.range.start
                    && picker.token.trigger == token.trigger =>
            {
                if picker.token.query != token.query {
                    picker.selected = None;
                    self.scroll.scroll_to_item(0);
                    self.file_search = None;
                }
                picker.token = token;
            }
            _ => {
                self.open = Some(Picker::new(token));
                self.scroll.scroll_to_item(0);
                self.file_search = None;
                self.skills_load = None;
                self.skills = None;
                self.threads_load = None;
                self.threads = None;
            }
        }
        true
    }

    /// The files found for the query the picker has now.
    pub(super) fn files(&self) -> &[String] {
        match &self.open {
            Some(picker) if picker.files_query.as_ref() == Some(&picker.token.query) => {
                &picker.files
            }
            _ => &[],
        }
    }

    /// The skills read for this picker, once read.
    pub(super) fn skills(&self) -> Option<&[SkillChoice]> {
        self.skills.as_deref()
    }

    /// Whether the skills of this picker still need to be read.
    pub(super) const fn needs_skills(&self) -> bool {
        self.skills_load.is_none()
    }

    pub(super) fn load_skills(&mut self, task: Task<()>) {
        self.skills_load = Some(task);
    }

    pub(super) fn set_skills(&mut self, skills: Vec<SkillChoice>) {
        self.skills = Some(skills);
    }

    /// The threads read for this picker, once read.
    pub(super) fn threads(&self) -> Option<&[ThreadChoice]> {
        self.threads.as_deref()
    }

    /// Whether the threads of this picker still need to be read.
    pub(super) fn needs_threads(&self) -> bool {
        self.threads_load.is_none()
            && self
                .open
                .as_ref()
                .is_some_and(|picker| mention_picker::lists_threads(&picker.token))
    }

    pub(super) fn load_threads(&mut self, task: Task<()>) {
        self.threads_load = Some(task);
    }

    pub(super) fn set_threads(&mut self, threads: Vec<ThreadChoice>) {
        self.threads = Some(threads);
    }

    /// The mention query whose checkout files and folders still need to be searched, and what
    /// to search for.
    pub(super) fn files_to_search(&self) -> Option<(String, String)> {
        let picker = self.open.as_ref()?;
        let query = &picker.token.query;
        let search = mention_picker::entries_query(&picker.token)?;
        (picker.files_query.as_ref() != Some(query) && self.file_search.is_none())
            .then(|| (query.clone(), search.to_owned()))
    }

    /// Whether the picker still waits for what it lists: the files of its query, or the threads
    /// or the skills it shows.
    pub(super) fn loading(&self) -> bool {
        let Some(picker) = &self.open else {
            return false;
        };
        let files = mention_picker::entries_query(&picker.token).is_some()
            && picker.files_query.as_ref() != Some(&picker.token.query);
        let threads = mention_picker::lists_threads(&picker.token) && self.threads.is_none();
        files || threads || self.skills.is_none()
    }

    pub(super) fn search_files(&mut self, task: Task<()>) {
        self.file_search = Some(task);
    }

    /// Takes the files only if their query is still active.
    pub(super) fn set_files(&mut self, query: String, files: impl FnOnce() -> Vec<String>) -> bool {
        let Some(picker) = self
            .open
            .as_mut()
            .filter(|picker| picker.token.query == query)
        else {
            return false;
        };
        picker.files = files();
        picker.files_query = Some(query);
        true
    }

    /// Moves the choice among the items by `step`, wrapping around, and scrolls to it when an
    /// open picker has items.
    pub(super) fn step(&mut self, items: &[Item], step: isize) -> bool {
        let Some(picker) = self.open.as_mut().filter(|_| !items.is_empty()) else {
            return false;
        };
        let selected = picker.selected_index(items).map_or(0, |index| {
            (index.cast_signed() + step)
                .rem_euclid(items.len().cast_signed())
                .cast_unsigned()
        });
        picker.selected = Some(items[selected].clone());
        self.scroll.scroll_to_item(selected);
        true
    }

    /// Closes the picker until the caret leaves its word; whether one was open.
    pub(super) fn dismiss(&mut self) -> bool {
        let Some(picker) = self.open.take() else {
            return false;
        };
        self.dismissed = Some(picker.token.range.start);
        self.file_search = None;
        true
    }

    /// Lets the picker of the word follow it again, after a category was entered on it.
    pub(super) const fn reopen(&mut self) {
        self.dismissed = None;
    }

    /// Closes the picker for its choice to be taken, and gives the word the choice replaces.
    pub(super) fn confirm(&mut self) -> Option<Range<usize>> {
        let picker = self.open.take()?;
        self.dismissed = Some(picker.token.range.start);
        self.file_search = None;
        Some(picker.token.range)
    }

    /// The chosen item among the items.
    pub(super) fn selection(&self, items: Vec<Item>) -> Option<Item> {
        let picker = self.open.as_ref()?;
        let index = picker.selected_index(&items)?;
        items.into_iter().nth(index)
    }

    pub(super) const fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }
}

impl ThreadView {
    /// The keys of the open picker's items, in order, a file or folder by its path; `None`
    /// while no picker is open.
    pub fn picker_labels(&self, cx: &App) -> Option<Vec<String>> {
        self.picker_items(cx)
            .map(|items| items.iter().map(Item::key).collect())
    }

    /// Whether the mentions list the people, which needs an account (L14).
    pub const fn set_mention_users(&mut self, users: bool) {
        self.mention_users = users;
    }

    /// Whether a picker is open with an item to choose, so it takes the keys.
    pub(super) fn picker_takes_keys(&self, cx: &App) -> bool {
        self.picker_items(cx).is_some_and(|items| !items.is_empty())
    }

    pub(super) fn picker_items(&self, cx: &App) -> Option<Vec<Item>> {
        let picker = self.picker.open()?;
        let terminals = self.terminal_choices(cx);
        let projects = self.project_choices(cx);
        let sources = Sources {
            entries: self.picker.files(),
            threads: self.picker.threads().unwrap_or_default(),
            projects: &projects,
            terminals: &terminals,
            skills: self.picker.skills().unwrap_or_default(),
            users: self.mention_users,
        };
        let mut items = mention_picker::items(&picker.token, sources);
        if !self.store.read(cx).can_start_review() {
            items.retain(|item| *item != Item::Command(Command::Review));
        }
        Some(items)
    }

    /// The projects of the thread a new terminal can open in (#174): its checkout, the attached
    /// projects and the virtual workspace members, including those in attached workspaces.
    pub(super) fn project_choices(&self, cx: &App) -> Vec<ProjectChoice> {
        let Some(place) = self.store.read(cx).place() else {
            return Vec::new();
        };
        let own = place.project.clone().unwrap_or_else(|| {
            place
                .root
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
        });
        std::iter::once(ProjectChoice {
            label: own,
            dir: None,
        })
        .chain(place.attached.iter().map(|attached| ProjectChoice {
            label: attached.alias.clone(),
            dir: Some(attached.root.clone()),
        }))
        .chain(place.terminal_members.iter().map(|member| ProjectChoice {
            label: member.alias.clone(),
            dir: Some(member.root.clone()),
        }))
        .collect()
    }

    pub(super) fn terminal_choices(&self, cx: &App) -> Vec<TerminalChoice> {
        self.terminals()
            .read(cx)
            .all()
            .iter()
            // The agent's background commands are not shells the person brings inline (#175).
            .filter(|terminal| terminal.read(cx).info().agent.is_none())
            .map(|terminal| {
                let info = terminal.read(cx).info();
                let dir = info.dir.file_name().unwrap_or_default().to_string_lossy();
                TerminalChoice {
                    id: info.id,
                    label: format!("{} — {dir}", info.title),
                }
            })
            .collect()
    }

    /// Follows the word at the caret: a picker opens on an `@` or `/` word and closes off it.
    pub(super) fn sync_picker(&mut self, window: &Window, cx: &Context<Self>) {
        let token = if self.editing.is_some() {
            None
        } else {
            let selections = self.selection_offsets(cx);
            let caret = match selections.as_slice() {
                [selection] if selection.start == selection.end => self.caret_in_draft(cx),
                _ => None,
            };
            caret.and_then(|caret| token_at(&self.draft_text(cx), caret))
        };
        let Some(token) = token else {
            self.picker.close();
            return;
        };
        if self.picker.follow(token) {
            self.load_picker(window, cx);
        }
    }

    /// Reads the skills for this picker and the checkout files for each mention query.
    fn load_picker(&mut self, window: &Window, cx: &Context<Self>) {
        if self.picker.needs_skills() {
            let read = self.store.read(cx).invocable_skills();
            self.picker
                .load_skills(cx.spawn_in(window, async move |this, cx| {
                    let read = flatten(read.await);
                    this.update(cx, |this, cx| {
                        this.picker.set_skills(read.unwrap_or_else(|error| {
                            tracing::warn!(%error, "the skills could not be read");
                            Vec::new()
                        }));
                        cx.notify();
                    })
                    .ok();
                }));
        }
        if self.picker.needs_threads() {
            let read = self.store.read(cx).mention_threads();
            self.picker
                .load_threads(cx.spawn_in(window, async move |this, cx| {
                    let read = flatten(read.await);
                    this.update(cx, |this, cx| {
                        this.picker.set_threads(read.unwrap_or_else(|error| {
                            tracing::warn!(%error, "the threads could not be read");
                            Vec::new()
                        }));
                        cx.notify();
                    })
                    .ok();
                }));
        }
        let Some((query, wanted)) = self.picker.files_to_search() else {
            return;
        };
        let search = self.store.read(cx).search_entries(wanted, MATCH_LIMIT);
        self.picker
            .search_files(cx.spawn_in(window, async move |this, cx| {
                let found = flatten(search.await);
                this.update(cx, |this, cx| {
                    let found = || {
                        found.unwrap_or_else(|error| {
                            tracing::warn!(%error, "the checkout's files could not be read");
                            Vec::new()
                        })
                    };
                    if this.picker.set_files(query, found) {
                        cx.notify();
                    }
                })
                .ok();
            }));
    }

    /// Opens the mentions at the caret, as ctrl-space (`MentionPickerInvoke`): it types the `@`,
    /// after a space when the caret follows a word.
    pub fn invoke_mention_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(caret) = self.caret_in_draft(cx) else {
            return;
        };
        if self.editing.is_some() {
            return;
        }
        let draft = self.draft_text(cx);
        let space = draft[..caret]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_whitespace());
        let text = if space { " @" } else { "@" };
        self.editor
            .update(cx, |editor, cx| editor.insert(text, window, cx));
    }

    /// Moves the picker's choice by `step` items, wrapping around.
    pub(super) fn move_picker(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(items) = self.picker_items(cx) else {
            return;
        };
        if self.picker.step(&items, step) {
            cx.notify();
        }
    }

    /// Closes the picker until the caret leaves its word (`MentionPickerCancel`).
    pub(super) fn dismiss_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker.dismiss() {
            cx.notify();
        }
    }

    fn picker_selection(&self, cx: &App) -> Option<Item> {
        self.picker.selection(self.picker_items(cx)?)
    }

    /// Takes the picker's choice (`MentionPickerConfirm`): a category types its prefix and lists
    /// its items; a file or folder goes into the draft as an exact file mention, a thread and
    /// "Ask about using Trama" as their links, a terminal's screen as an attachment and a skill as
    /// `/name` at the draft's start. "New Terminal" opens a terminal, and a command runs.
    fn confirm_picker(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.picker.confirm() else {
            return;
        };
        match item {
            Item::Category(category) => self.enter_category(range, category, window, cx),
            Item::Documentation => {
                self.replace_in_draft(range, &documentation_mention(), window, cx);
            }
            Item::Entry(path) => {
                self.replace_in_draft(range, &exact_file_mention(&path), window, cx);
            }
            Item::Thread(thread) => {
                self.replace_in_draft(range, &thread_mention(thread.id, &thread.title), window, cx);
            }
            Item::NewTerminal => {
                self.replace_in_draft(range, "", window, cx);
                self.open_terminal(cx);
            }
            Item::Project(project) => {
                self.replace_in_draft(range, "", window, cx);
                self.open_terminal_in(project.dir, cx);
            }
            Item::Terminal(terminal) => {
                self.replace_in_draft(range, "", window, cx);
                self.mention_terminal(&terminal, window, cx);
            }
            Item::Skill(skill) => self.insert_skill(range, &skill.name, window, cx),
            Item::Command(command) => {
                self.replace_in_draft(range, "", window, cx);
                self.run_command(command, window, cx);
            }
        }
        cx.notify();
    }

    /// Types the category's prefix in place of the word, as the reference's `@file:`, and opens
    /// the picker of its items on it.
    fn enter_category(
        &mut self,
        range: Range<usize>,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("@{}", category.prefix());
        let caret = range.start + text.len();
        self.parts.draft.update(cx, |draft, cx| {
            draft.edit([(range, text.as_str())], None, cx);
        });
        self.picker.reopen();
        self.put_caret_in_draft(caret, window, cx);
        self.sync_picker(window, cx);
    }

    /// Puts the text in place of the range of the draft, followed by a space, or takes the range
    /// out with the space after it when the text is empty; the caret goes after the text.
    fn replace_in_draft(
        &mut self,
        range: Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.draft_text(cx);
        let after = &draft[range.end..];
        let (range, text) = if text.is_empty() {
            let end = range.end + usize::from(after.starts_with(' '));
            (range.start..end, String::new())
        } else if after.starts_with(char::is_whitespace) {
            (range, text.to_owned())
        } else {
            (range, format!("{text} "))
        };
        let caret = range.start + text.len();
        self.parts.draft.update(cx, |draft, cx| {
            draft.edit([(range, text.as_str())], None, cx);
        });
        self.put_caret_in_draft(caret, window, cx);
        self.rendered.invalidate();
        self.render_markdown(window, cx);
    }

    /// Puts the skill at the start of the draft, where the runtime expands it, in place of the
    /// word that chose it.
    fn insert_skill(
        &mut self,
        range: Range<usize>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let command = format!("/{name}");
        let draft = self.draft_text(cx);
        if draft[..range.start].trim().is_empty() {
            self.replace_in_draft(0..range.end, &command, window, cx);
            return;
        }
        self.replace_in_draft(range, "", window, cx);
        let caret = self.caret_in_draft(cx).unwrap_or_default();
        let start = format!("{command} ");
        self.parts.draft.update(cx, |draft, cx| {
            draft.edit([(0..0, start.as_str())], None, cx);
        });
        self.put_caret_in_draft(caret + start.len(), window, cx);
        self.rendered.invalidate();
        self.render_markdown(window, cx);
    }

    /// Attaches what the terminal's screen shows to the draft, as a pasted text.
    fn mention_terminal(
        &mut self,
        terminal: &TerminalChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entity) = self.terminals().read(cx).terminal(terminal.id, cx) else {
            return;
        };
        let attachment = Attachment::new(
            format!("terminal-{}.txt", terminal.id),
            entity.read(cx).screen_text(),
        );
        let line = self.store.update(cx, |store, _| {
            let id = store.add_attachment(attachment.clone());
            composer::attachment_line(&id, &attachment)
        });
        self.insert_line(&line, window, cx);
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Fork => self.store.update(cx, |store, cx| store.fork(None, cx)),
            Command::Review => self.start_review(window, cx),
            Command::Archive => self
                .store
                .update(cx, |_, cx| cx.emit(ThreadStoreEvent::ArchiveRequested)),
            Command::Compact => self.compact_now(cx),
            Command::AddProject => self.toggle_add_project_menu(window, cx),
            Command::ChangeModel => self.toggle_model_menu(window, cx),
            Command::SetThinkingLevel => self.toggle_effort_menu(cx),
            Command::ResetForkIntroduction => {
                super::set_fork_introduction(&self.settings_file, false, cx);
            }
        }
    }

    /// The view's element with the picker's actions.
    pub(super) fn with_picker_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &MentionPickerInvoke, window, cx| {
                this.invoke_mention_picker(window, cx);
            }))
            .on_action(cx.listener(|this, _: &MentionPickerNext, _, cx| this.move_picker(1, cx)))
            .on_action(cx.listener(|this, _: &MentionPickerPrev, _, cx| this.move_picker(-1, cx)))
            .on_action(cx.listener(|this, _: &MentionPickerConfirm, window, cx| {
                if let Some(item) = this.picker_selection(cx) {
                    this.confirm_picker(item, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &MentionPickerConfirmAndSend, window, cx| {
                    if let Some(item @ Item::Skill(_)) = this.picker_selection(cx) {
                        this.confirm_picker(item, window, cx);
                    }
                    this.send(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &MentionPickerCancel, _, cx| this.dismiss_picker(cx)))
            .on_action(cx.listener(|this, _: &MentionPickerDismissOnNav, _, cx| {
                this.dismiss_picker(cx);
                cx.propagate();
            }))
    }

    /// The transcript's editor, with the open picker over its bottom, above the composer bar.
    pub(super) fn render_transcript(&self, cx: &Context<Self>) -> Div {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            // With the gutter of the avatars, the text starts about 50 px in, as the reference's.
            .pl(px(18.))
            .pt_2()
            .child(
                div()
                    .debug_selector(|| "transcript-editor".to_owned())
                    .relative()
                    .size_full()
                    .max_w(px(760.))
                    .capture_any_mouse_down(cx.listener(
                        |this, event: &gpui::MouseDownEvent, _, cx| {
                            this.link_press = (event.button == gpui::MouseButton::Left
                                && event.click_count == 1
                                && event.modifiers.secondary(cx))
                            .then_some(event.position);
                        },
                    ))
                    .on_mouse_up_out(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.link_press = None),
                    )
                    .capture_any_mouse_up(cx.listener(Self::finish_link_click))
                    .child(self.editor.clone())
                    .when(!self.gutter_avatars.is_empty(), |this| {
                        this.child(self.render_gutter_avatars(cx))
                    }),
            )
            .when_some(self.render_picker(cx), |this, picker| {
                this.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .left(px(50.))
                        .right_2()
                        .child(picker),
                )
            })
    }

    fn finish_link_click(
        &mut self,
        event: &gpui::MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != gpui::MouseButton::Left {
            return;
        }
        let Some(pressed_at) = self.link_press.take() else {
            return;
        };
        let movement = event.position - pressed_at;
        let editor = self.editor.read(cx);
        if event.modifiers.secondary(cx)
            && movement.x.abs() <= px(4.)
            && movement.y.abs() <= px(4.)
            && editor.has_pending_selection()
            && !editor.has_pending_nonempty_selection()
        {
            cx.defer_in(window, |this, _, cx| {
                this.open_link_at_caret(cx);
            });
        }
    }

    /// The open picker's card, above the composer bar.
    fn render_picker(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let items = self.picker_items(cx)?;
        let picker = self.picker.open()?;
        let slash = picker.token.trigger == Trigger::Slash;
        let height = if slash {
            SLASH_PICKER_MAX_HEIGHT
        } else {
            PICKER_MAX_HEIGHT
        };
        let card = v_flex()
            .id("mention-picker")
            .debug_selector(|| "mention-picker".to_owned())
            .w(px(PICKER_WIDTH))
            .max_w_full()
            .min_w_0()
            .max_h(px(height))
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER))
            .bg(color(style::ELEMENT_BACKGROUND))
            .shadow_md()
            .overflow_y_scroll()
            .track_scroll(self.picker.scroll());
        if items.is_empty() {
            if self.picker.loading() {
                return None;
            }
            let empty = mention_picker::empty_text(&picker.token);
            return Some(
                card.child(
                    div()
                        .debug_selector(|| "mention-empty".to_owned())
                        .px_3()
                        .py_1()
                        .child(Label::new(empty).size(LabelSize::Small).color(Color::Muted)),
                )
                .into_any_element(),
            );
        }
        let selected = picker.selected_index(&items);
        let mut card = card;
        let mut section = None;
        for (index, item) in items.iter().enumerate() {
            let row =
                Self::render_picker_row(index, item, &picker.token, selected == Some(index), cx);
            if let Some(heading) = mention_picker::section(&picker.token, item)
                && section != Some(heading)
            {
                section = Some(heading);
                card = card.child(
                    v_flex()
                        .child(
                            div()
                                .debug_selector(move || format!("mention-section-{heading}"))
                                .px_3()
                                .pt_1()
                                .pb_0p5()
                                .child(
                                    Label::new(heading)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                ),
                        )
                        .child(row),
                );
            } else {
                card = card.child(row);
            }
        }
        let documented = selected
            .and_then(|index| items.get(index))
            .filter(|_| !slash)
            .and_then(|item| {
                item.documentation()
                    .map(|description| (item.label(), description))
            });
        Some(match documented {
            Some((label, description)) => h_flex()
                .items_start()
                .gap_2()
                .child(card)
                .child(Self::render_mention_documentation(label, description))
                .into_any_element(),
            None => card.into_any_element(),
        })
    }

    fn render_mention_documentation(label: String, description: &str) -> Div {
        v_flex()
            .debug_selector(|| "mention-documentation".to_owned())
            .w(px(216.))
            .min_w_0()
            .max_h(px(224.))
            .overflow_hidden()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER))
            .bg(color(style::ELEMENT_BACKGROUND))
            .child(Label::new(label).size(LabelSize::Small).truncate())
            .child(
                Label::new(description.to_owned())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
    }

    fn render_picker_row(
        index: usize,
        item: &Item,
        token: &Token,
        selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = item.label();
        let icon = match item {
            // As the reference's, a project under "New Terminal" is its name alone.
            Item::Project(_) => None,
            _ => Some(Self::picker_icon(item)),
        };
        let selector = format!("mention-item-{}", item.key());
        let detail = item
            .detail()
            .filter(|_| token.trigger == Trigger::Slash || !matches!(item, Item::Skill(_)));
        let detail = detail.map(str::to_owned);
        let item = item.clone();
        let token = token.clone();
        h_flex()
            .debug_selector(move || selector)
            .id(("mention-item", index))
            .mx_1()
            .px_2()
            .py_0p5()
            .gap_2()
            .rounded_sm()
            .when(selected, |row| row.bg(color(style::ROW_SELECTED)))
            .hover(|row| row.bg(color(style::ROW_HOVER)))
            .when_some(icon, |row, icon| {
                row.child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
            })
            .child(Label::new(label).size(LabelSize::Small).single_line())
            .when_some(detail, |row, detail| {
                row.child(
                    Label::new(detail)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .single_line()
                        .truncate(),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if this
                        .picker
                        .open()
                        .is_some_and(|picker| picker.token == token)
                        && this
                            .picker_items(cx)
                            .is_some_and(|items| items.contains(&item))
                    {
                        this.confirm_picker(item.clone(), window, cx);
                    }
                }),
            )
            .into_any_element()
    }

    /// The icon of a row of the mentions.
    fn picker_icon(item: &Item) -> IconName {
        match item {
            Item::Documentation => IconName::Book,
            Item::Category(Category::Users) => IconName::Person,
            Item::Category(Category::Threads) | Item::Thread(_) => IconName::Chat,
            Item::Category(Category::Terminals) | Item::NewTerminal | Item::Terminal(_) => {
                IconName::Terminal
            }
            Item::Entry(_) if item.is_folder() => IconName::Folder,
            Item::Category(Category::Files) | Item::Entry(_) => IconName::File,
            Item::Skill(_) => IconName::Sparkle,
            Item::Command(_) => IconName::Slash,
            Item::Project(_) => IconName::Folder,
        }
    }
}

#[cfg(test)]
#[path = "prefixes_tests.rs"]
mod tests;
