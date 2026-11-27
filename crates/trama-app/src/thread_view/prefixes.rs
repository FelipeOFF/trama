//! The composer's `@` and `/` pickers in the thread view (#147, L40), as the reference's mention
//! picker: they follow the word at the caret of the draft, list what it can complete, and take
//! the keys while they have items (`MentionPickerOpen`).
//!
//! `?` at the start of the draft is typed as it is: the reference's `AddressDraftToAgent` acts
//! only in a thread with its chat mode, where a draft can go to the other people instead of the
//! agent. A thread of Trama has no chat mode, so every draft already goes to the agent.

use std::ops::Range;

use gpui::{AnyElement, MouseButton};
use trama_core::Attachment;
use ui::prelude::*;

use super::{ThreadView, flatten};
use crate::composer;
use crate::mention_picker::{
    self, Command, FILE_LIMIT, Item, NO_MATCHING_MENTIONS, NO_MATCHING_SLASH_COMMANDS, Picker,
    TerminalChoice, Trigger, token_at,
};
use crate::style::{self, color};
use crate::thread_store::ThreadStoreEvent;
use crate::{
    MentionPickerCancel, MentionPickerConfirm, MentionPickerConfirmAndSend, MentionPickerInvoke,
    MentionPickerNext, MentionPickerPrev,
};

/// The key context of the view while a picker has items to choose from.
pub const PICKER_CONTEXT: &str = "MentionPickerOpen";

/// The width of the picker's card.
const PICKER_WIDTH: f32 = 440.0;

impl ThreadView {
    /// The labels of the open picker's items, in order; `None` while no picker is open.
    pub fn picker_labels(&self, cx: &App) -> Option<Vec<String>> {
        self.picker_items(cx)
            .map(|items| items.iter().map(Item::label).collect())
    }

    /// Whether a picker is open with an item to choose, so it takes the keys.
    pub(super) fn picker_takes_keys(&self, cx: &App) -> bool {
        self.picker_items(cx).is_some_and(|items| !items.is_empty())
    }

    pub(super) fn picker_items(&self, cx: &App) -> Option<Vec<Item>> {
        let picker = self.picker.as_ref()?;
        let files: &[String] = if picker.files_query.as_ref() == Some(&picker.token.query) {
            &picker.files
        } else {
            &[]
        };
        let skills = self.skills.as_deref().unwrap_or_default();
        Some(mention_picker::items(
            &picker.token,
            files,
            &self.terminal_choices(cx),
            skills,
        ))
    }

    fn terminal_choices(&self, cx: &App) -> Vec<TerminalChoice> {
        self.terminals
            .read(cx)
            .all()
            .iter()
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
            self.picker = None;
            self.picker_dismissed = None;
            return;
        };
        if self.picker_dismissed == Some(token.range.start) {
            return;
        }
        self.picker_dismissed = None;
        match &mut self.picker {
            Some(picker)
                if picker.token.range.start == token.range.start
                    && picker.token.trigger == token.trigger =>
            {
                if picker.token.query != token.query {
                    picker.selected = 0;
                }
                picker.token = token;
            }
            _ => self.picker = Some(Picker::new(token)),
        }
        self.load_picker(window, cx);
    }

    /// Reads what the picker lists from the runtime: the skills once, and the files of the
    /// checkout for each query of the mentions.
    fn load_picker(&mut self, window: &Window, cx: &Context<Self>) {
        if self.skills.is_none() && !self.loading_skills {
            self.loading_skills = true;
            let read = self.store.read(cx).invocable_skills();
            cx.spawn_in(window, async move |this, cx| {
                let read = flatten(read.await);
                this.update(cx, |this, cx| {
                    this.loading_skills = false;
                    this.skills = Some(read.unwrap_or_else(|error| {
                        tracing::warn!(%error, "the skills could not be read");
                        Vec::new()
                    }));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        let Some(picker) = &mut self.picker else {
            return;
        };
        let query = picker.token.query.clone();
        if picker.token.trigger != Trigger::Mention
            || picker.files_query.as_ref() == Some(&query)
            || picker.searching.as_ref() == Some(&query)
        {
            return;
        }
        picker.searching = Some(query.clone());
        let search = self.store.read(cx).search_files(query.clone(), FILE_LIMIT);
        cx.spawn_in(window, async move |this, cx| {
            let found = flatten(search.await);
            this.update(cx, |this, cx| {
                let Some(picker) = &mut this.picker else {
                    return;
                };
                if picker.searching.as_ref() == Some(&query) {
                    picker.searching = None;
                }
                match found {
                    Ok(files) if picker.token.query == query => {
                        picker.files = files;
                        picker.files_query = Some(query);
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(error) => tracing::warn!(%error, "the checkout's files could not be read"),
                }
            })
            .ok();
        })
        .detach();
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
        let count = self.picker_items(cx).map_or(0, |items| items.len());
        let Some(picker) = &mut self.picker else {
            return;
        };
        if count == 0 {
            return;
        }
        let count = count.cast_signed();
        picker.selected = (picker.selected.cast_signed() + step)
            .rem_euclid(count)
            .cast_unsigned();
        cx.notify();
    }

    /// Closes the picker until the caret leaves its word (`MentionPickerCancel`).
    pub(super) fn dismiss_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = self.picker.take() {
            self.picker_dismissed = Some(picker.token.range.start);
            cx.notify();
        }
    }

    /// Chooses the item with the index, as a click on its row.
    pub fn choose_picker_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(picker) = &mut self.picker {
            picker.selected = index;
        }
        self.confirm_picker(false, window, cx);
    }

    /// Takes the picker's choice (`MentionPickerConfirm`): a file goes into the draft as
    /// `@path`, a terminal's screen as an attachment and a skill as `/name` at the draft's start,
    /// "New Terminal" opens a terminal, and a command runs. With `send`, the draft is sent after,
    /// as the reference's `MentionPickerConfirmAndSend`.
    pub(super) fn confirm_picker(
        &mut self,
        send: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(items) = self.picker_items(cx) else {
            return;
        };
        let Some(picker) = self.picker.take() else {
            return;
        };
        let Some(item) = items
            .get(picker.selected)
            .or_else(|| items.first())
            .cloned()
        else {
            self.picker = Some(picker);
            return;
        };
        self.picker_dismissed = Some(picker.token.range.start);
        let range = picker.token.range;
        match item {
            Item::File(path) => self.replace_in_draft(range, &format!("@{path}"), window, cx),
            Item::NewTerminal => {
                self.replace_in_draft(range, "", window, cx);
                self.open_terminal(cx);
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
        if send {
            self.send(window, cx);
        }
        cx.notify();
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
        self.draft.update(cx, |draft, cx| {
            draft.edit([(range, text.as_str())], None, cx);
        });
        self.put_caret_in_draft(caret, window, cx);
        self.rendered = None;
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
        self.draft.update(cx, |draft, cx| {
            draft.edit([(0..0, start.as_str())], None, cx);
        });
        self.put_caret_in_draft(caret + start.len(), window, cx);
        self.rendered = None;
        self.render_markdown(window, cx);
    }

    /// Attaches what the terminal's screen shows to the draft, as a pasted text.
    fn mention_terminal(
        &mut self,
        terminal: &TerminalChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entity) = self.terminals.read(cx).terminal(terminal.id, cx) else {
            return;
        };
        let attachment = Attachment {
            name: format!("terminal-{}.txt", terminal.id),
            text: entity.read(cx).screen_text(),
        };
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
                this.confirm_picker(false, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &MentionPickerConfirmAndSend, window, cx| {
                    this.confirm_picker(true, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &MentionPickerCancel, _, cx| this.dismiss_picker(cx)))
    }

    /// The transcript's editor, with the open picker over its bottom, above the composer bar.
    pub(super) fn render_transcript(&self, cx: &Context<Self>) -> Div {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .pl(px(50.))
            .pt_2()
            .child(
                div()
                    .debug_selector(|| "transcript-editor".to_owned())
                    .size_full()
                    .max_w(px(760.))
                    .child(self.editor.clone()),
            )
            .when_some(self.render_picker(cx), |this, picker| {
                this.child(div().absolute().bottom_2().left(px(50.)).child(picker))
            })
    }

    /// The open picker's card, above the composer bar.
    fn render_picker(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let items = self.picker_items(cx)?;
        let picker = self.picker.as_ref()?;
        let card = v_flex()
            .debug_selector(|| "mention-picker".to_owned())
            .w(px(PICKER_WIDTH))
            .max_h(px(320.))
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER))
            .bg(color(style::ELEMENT_BACKGROUND))
            .shadow_md()
            .overflow_hidden();
        if items.is_empty() {
            let loading = picker.token.trigger == Trigger::Mention
                && picker.files_query.as_ref() != Some(&picker.token.query);
            if loading || self.skills.is_none() {
                return None;
            }
            let empty = match picker.token.trigger {
                Trigger::Mention => NO_MATCHING_MENTIONS,
                Trigger::Slash => NO_MATCHING_SLASH_COMMANDS,
            };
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
        let selected = picker.selected.min(items.len() - 1);
        let mut card = card;
        let mut section = None;
        for (index, item) in items.iter().enumerate() {
            if section != Some(item.section()) {
                section = Some(item.section());
                card = card.child(
                    div().px_3().pt_1().pb_0p5().child(
                        Label::new(item.section())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
                );
            }
            card = card.child(Self::render_picker_row(index, item, index == selected, cx));
        }
        Some(card.into_any_element())
    }

    fn render_picker_row(
        index: usize,
        item: &Item,
        selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = item.label();
        let icon = match item {
            Item::File(_) => IconName::File,
            Item::NewTerminal | Item::Terminal(_) => IconName::Terminal,
            Item::Skill(_) => IconName::Sparkle,
            Item::Command(_) => IconName::Slash,
        };
        let selector = format!("mention-item-{label}");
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
            .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
            .child(Label::new(label).size(LabelSize::Small).single_line())
            .when_some(item.detail().map(str::to_owned), |row, detail| {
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
                    this.choose_picker_item(index, window, cx);
                }),
            )
            .into_any_element()
    }
}
