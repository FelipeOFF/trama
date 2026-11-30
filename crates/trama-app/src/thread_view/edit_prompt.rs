//! The edit of an earlier prompt in place, as in the reference: typing in it moves it into an
//! editable buffer between the read-only parts around it, with the warning that sending removes
//! the later messages, and ⎋ puts it back as it was.

use std::ops::Range;

use editor::{MultiBufferOffset, SelectionEffects, actions::MoveToEnd};
use gpui::{Focusable as _, Global, KeystrokeEvent, Subscription};
use trama_core::MessageId;
use ui::prelude::*;

use super::ThreadView;
use crate::style::{self, color};
use crate::thread_store::SUBAGENT_CANT_REVERT;
use crate::transcript::Document;

/// The reference's warning while the person edits an earlier prompt.
pub const EDIT_WARNING_TITLE: &str = "You're editing an earlier message";
pub const EDIT_WARNING: &str = "Sending this edit will remove later messages and stop any \
in-progress response. Press Escape to cancel editing.";

/// Whether the person chose "Don't show this again" on the warning of an edit. As in the
/// reference, it lasts while the app runs.
#[derive(Default)]
struct EditWarningDismissed(bool);

impl Global for EditWarningDismissed {}

/// The earlier prompt the person edits in place.
#[derive(Debug, Clone)]
pub(super) struct Editing {
    pub(super) message: MessageId,
    /// Its text in the store's document.
    pub(super) range: Range<usize>,
    pub(super) original: String,
}

impl ThreadView {
    /// The earlier prompt the person edits in place, if she edits one.
    pub fn edited_message(&self) -> Option<MessageId> {
        self.editing.as_ref().map(|editing| editing.message)
    }

    /// The text of the prompt the person edits, as she has it now.
    pub fn edited_text(&self, cx: &App) -> Option<String> {
        self.editing
            .as_ref()
            .map(|_| self.parts.edited.read(cx).text())
    }

    /// Whether the view shows the warning of an edit of an earlier prompt.
    pub fn shows_edit_warning(&self, cx: &App) -> bool {
        self.editing.is_some()
            && !cx
                .try_global::<EditWarningDismissed>()
                .is_some_and(|dismissed| dismissed.0)
    }

    /// Hides the warning of an edit while the app runs, as "Don't show this again".
    pub fn dismiss_edit_warning(&mut self, cx: &mut Context<Self>) {
        cx.set_global(EditWarningDismissed(true));
        cx.notify();
    }

    /// Starts editing the earlier prompt in place, with the caret where it was. A message the
    /// transcript does not show as an editable prompt is left alone.
    pub fn edit_prompt(&mut self, message: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.update(cx, |store, cx| {
            store.refuse_on_subagent(None, SUBAGENT_CANT_REVERT, cx)
        }) {
            return;
        }
        if self.editing.is_some() || self.images.saving() {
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
        self.parts.history.update(cx, |history, cx| {
            history.set_text(before(&text, &range), cx)
        });
        let original = text[range.clone()].to_owned();
        self.parts
            .edited
            .update(cx, |edited, cx| edited.set_text(original.as_str(), cx));
        self.parts
            .tail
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
        self.rendered.invalidate();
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
        self.parts
            .history
            .update(cx, |history, cx| history.set_text(text.as_str(), cx));
        self.parts
            .edited
            .update(cx, |edited, cx| edited.set_text("", cx));
        self.parts.tail.update(cx, |tail, cx| tail.set_text("", cx));
        self.set_excerpts(cx);
        let at = MultiBufferOffset(editing.range.end);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at..at]);
            });
        });
        self.rendered.invalidate();
        self.render_markdown(window, cx);
        self.paint_highlights(cx);
        cx.notify();
    }

    /// Sends the edited prompt in place of the earlier one; an edit that changed nothing just
    /// ends, and an empty one is not sent.
    pub(super) fn send_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let text = self.parts.edited.read(cx).text().trim().to_owned();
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
    pub(super) fn intercept_edits(cx: &mut Context<Self>) -> Subscription {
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
                if let Some(typed) = event.keystroke.key_char.as_deref()
                    && view.comment_by_typing(typed, window, cx)
                {
                    cx.stop_propagation();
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

    /// The transcript as the view shows it: the store's, with the edited prompt's text in place.
    pub(super) fn shown(&self, cx: &App) -> Document {
        match &self.editing {
            Some(editing) => self
                .document
                .with_prompt_text(&editing.range, &self.parts.edited.read(cx).text()),
            None => self.document.clone(),
        }
    }

    /// Whether the edit of the earlier prompt holds in the store's new document: the prompt and
    /// everything before it read as they did, and only what follows changed.
    pub(super) fn keep_edit(&self, document: &Document) -> bool {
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

    /// The reference's warning while the person edits an earlier prompt.
    pub(super) fn render_edit_warning(cx: &Context<Self>) -> impl IntoElement {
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
}

/// The transcript before the prompt at `range`, less the line break the excerpts put between them.
fn before<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    text.get(..range.start.saturating_sub(1))
        .unwrap_or_default()
}

/// The transcript after the prompt at `range`, less the line break the excerpts put between them.
pub(super) fn after<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    text.get(range.end + 1..).unwrap_or_default()
}

/// Whether the keystroke types or deletes text, as one that starts the edit of a prompt.
fn edits_text(event: &KeystrokeEvent) -> bool {
    let keystroke = &event.keystroke;
    let modifiers = &keystroke.modifiers;
    if keystroke.key == "tab" || modifiers.platform || modifiers.control || modifiers.function {
        return false;
    }
    keystroke.key_char.is_some() || matches!(keystroke.key.as_str(), "backspace" | "delete")
}

/// Whether the keystroke types the `!` that opens a shell at the start of a composer line.
fn opens_shell(event: &KeystrokeEvent) -> bool {
    event.keystroke.key_char.as_deref() == Some("!")
}
