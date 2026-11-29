//! The transcript's context menu (#142) and the highlights of the thread (#149): Open Link, the
//! highlight of the selection with or without a note, Fork Thread, Start Review and Create Inline
//! Terminal, and the excerpts the transcript tints.

use std::ops::Range;

use editor::{Editor, MultiBufferOffset, SelectionEffects, ToOffset as _, scroll::Autoscroll};
use gpui::{Entity, Focusable as _, HighlightStyle, anchored, deferred};
use trama_core::{HighlightId, MessageId};
use trama_runtime::NewHighlight;
use ui::prelude::*;

use super::{COMMENTED, HIGHLIGHTED, ThreadView};
use crate::markdown::link_at;
use crate::style::{self, color};
use crate::thread_store::ThreadStore;
use crate::transcript::{Document, located_entries};

/// The key context of the note typed for a new highlight.
pub const HIGHLIGHT_NOTE_CONTEXT: &str = "HighlightNote";

/// A highlight with a note, while the person types the note.
pub(super) struct PendingNote {
    highlight: NewHighlight,
    editor: Entity<Editor>,
    position: gpui::Point<Pixels>,
}

/// The transcript's context menu: where it opened, the selected message and the selected excerpt,
/// captured before a refresh.
#[derive(Debug, Clone)]
pub(super) struct ThreadMenu {
    target: Option<ForkTarget>,
    link: Option<String>,
    position: gpui::Point<Pixels>,
    selection: Option<NewHighlight>,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum ForkTarget {
    Message(MessageId),
    Latest,
}

/// The reference's description of "Start Review".
pub const START_REVIEW_DESCRIPTION: &str = "Creates a fork that walks through the changes.";

impl ThreadView {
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
    pub(super) fn show_thread_menu(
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
    pub(super) fn highlight_of(&self, Range { start, end }: Range<usize>) -> Option<NewHighlight> {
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
    pub(super) fn take_selection(&mut self, cx: &App) -> Option<NewHighlight> {
        match self.thread_menu.take() {
            Some(menu) => menu.selection,
            None => self.highlight_of(self.selected_range(cx)),
        }
    }

    /// Selects and scrolls to the saved excerpt, expanding its message's folds if needed.
    pub fn reveal_highlight(
        &mut self,
        highlight: HighlightId,
        focus: bool,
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
            .or_else(|| self.expand_excerpt(kept.message, &kept.excerpt, kept.offset, window, cx));
        let Some(range) = range else {
            return;
        };
        self.select_transcript(range, window, cx);
        if focus {
            window.focus(&self.editor.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub(super) fn expand_excerpt(
        &mut self,
        message: MessageId,
        excerpt: &str,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let mut folds = self.document.closed_folds(message).peekable();
        folds.peek()?;
        let mut toggled = self.toggled.clone();
        toggled.extend(folds.map(|key| (key.to_owned(), true)));
        let entries = located_entries(&self.store.read(cx).turns());
        let expanded = Document::with_messages(&entries, &toggled, &[], &[]);
        let range = expanded.locate(message, excerpt, offset)?;
        self.toggled = toggled;
        self.sync_history(window, cx);
        Some(range)
    }

    /// Tints the excerpts of the thread's highlights in the transcript.
    pub(super) fn paint_highlights(&self, cx: &mut Context<Self>) {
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
        let commented: Vec<Range<usize>> = self
            .comment_cards(cx)
            .into_iter()
            .map(|(range, _)| range)
            .collect();
        self.editor.update(cx, |editor, cx| {
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let anchors = |ranges: &[Range<usize>]| {
                ranges
                    .iter()
                    .map(|range| {
                        snapshot.anchor_after(MultiBufferOffset(range.start))
                            ..snapshot.anchor_before(MultiBufferOffset(range.end))
                    })
                    .collect::<Vec<_>>()
            };
            let (highlighted, commented) = (anchors(&ranges), anchors(&commented));
            for (key, anchors, style) in [
                (HIGHLIGHTED, highlighted, highlighted_style()),
                (COMMENTED, commented, super::commented_style()),
            ] {
                editor.clear_highlights(key, cx);
                if !anchors.is_empty() {
                    editor.highlight_text(key, anchors, style, cx);
                }
            }
        });
    }

    /// A right click on the transcript opens the view's own menu instead of the editor's.
    pub(super) fn set_thread_menu(&self, cx: &mut Context<Self>) {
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

    /// The transcript's menu and the note of a new highlight, over the view.
    pub(super) fn with_overlays(&self, view: Div, cx: &Context<Self>) -> Div {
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
    pub(super) fn render_highlight_note(
        pending: &PendingNote,
        cx: &Context<Self>,
    ) -> impl IntoElement {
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

    pub(super) fn render_thread_menu(&self, cx: &Context<Self>) -> impl IntoElement {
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
