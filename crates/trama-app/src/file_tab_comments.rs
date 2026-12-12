//! The comments of a file tab (#208, L138), as the reference's `OpenFile`: the comment button of
//! the bar has three states, "Comments Hidden", the comments shown while typing edits the file
//! ("Comment Mode Off"), and "Comment Mode On", where typing adds a comment on the selection. A
//! click on the button, as ⌘⌥C, shows the hidden comments in the comment mode, or else enters the
//! mode or leaves it, as the reference's `toggle_editor_comment_mode`; ⌘⌥V shows or hides the
//! tab's comments; a right click opens the options, "Comment Mode" and "Show Comments" / "Hide
//! Comments". ⌥⌘M comments on the selection, or on the paragraph of the caret without one.
//!
//! As the reference, whether the comments show is the tab's, and the comment mode is the
//! window's, kept in the instance's settings (`file_pane.comment_mode`).
//!
//! A comment joins the thread's stack of comments not sent (#196); its card, and the card of a
//! delivered comment with the agent's replies, show under the line where its excerpt ends.

use std::path::{Path, PathBuf};

use editor::{Editor, MultiBufferOffset, display_map::CustomBlockId};
use gpui::{
    DismissEvent, Entity, Focusable as _, Global, KeystrokeEvent, Subscription, WeakEntity,
};
use language::Point;
use serde_json::Value;
use trama_core::FileExcerpt;
use trama_runtime::{Settings, SettingsScope, edit_settings_file};
use ui::{ButtonLike, ContextMenu, Tooltip, prelude::*};

use super::{Content, FileTab};
use crate::assets::{COMMENT_FILLED_ICON, COMMENT_HIDDEN_ICON, COMMENT_OUTLINED_ICON};
use crate::style::{self, color};
use crate::thread_view::{
    FileCommentCard, ThreadView, card_width, commented_style, file_comment_block,
    file_comment_cards,
};
use crate::{ToggleCommentMode, ToggleCommentVisibility};

/// The button's titles and tooltips in its three states, as the reference's.
pub const COMMENTS_HIDDEN: &str = "Comments Hidden";
pub const COMMENT_MODE_OFF: &str = "Comment Mode Off";
pub const COMMENT_MODE_ON: &str = "Comment Mode On";
pub const COMMENTS_HIDDEN_TOOLTIP: &str =
    "Click to show comments and enter Comment Mode; right-click for options";
pub const COMMENT_MODE_OFF_TOOLTIP: &str = "Typing edits the file; right-click for options";
pub const COMMENT_MODE_ON_TOOLTIP: &str = "Typing adds comments; right-click for options";
/// The right click's options.
pub const COMMENT_MODE: &str = "Comment Mode";
pub const SHOW_COMMENTS: &str = "Show Comments";
pub const HIDE_COMMENTS: &str = "Hide Comments";

/// The highlight of the excerpts with comments, past the keys of the rendered Markdown.
const COMMENTED: editor::HighlightKey = editor::HighlightKey::ConsoleAnsiHighlight(8);

/// The setting that keeps the comment mode.
const COMMENT_MODE_KEY: &str = "file_pane.comment_mode";

/// The window's comment mode, as the reference's `editor6::CommentMode`, and the settings file
/// that keeps it.
struct FileCommentMode {
    on: bool,
    file: PathBuf,
}

impl Global for FileCommentMode {}

/// Reads the comment mode from the instance's settings file, once.
pub fn load_comment_mode(file: &Path, cx: &mut App) {
    if cx.has_global::<FileCommentMode>() {
        return;
    }
    let on = Settings::load([(SettingsScope::Instance, file)])
        .and_then(|settings| settings.get::<bool>(COMMENT_MODE_KEY))
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "the comment mode setting could not be read; it stays off");
            None
        })
        .unwrap_or(false);
    cx.set_global(FileCommentMode {
        on,
        file: file.to_path_buf(),
    });
}

fn comment_mode_on(cx: &App) -> bool {
    cx.try_global::<FileCommentMode>()
        .is_some_and(|mode| mode.on)
}

/// Turns the comment mode on or off in every tab, and keeps it in the settings.
fn set_comment_mode_on(on: bool, cx: &mut App) {
    let Some(mode) = cx.try_global::<FileCommentMode>() else {
        cx.set_global(FileCommentMode {
            on,
            file: PathBuf::new(),
        });
        return;
    };
    if mode.on == on {
        return;
    }
    let file = mode.file.clone();
    cx.set_global(FileCommentMode {
        on,
        file: file.clone(),
    });
    if file.as_os_str().is_empty() {
        return;
    }
    let written = edit_settings_file(&file, |root| {
        let pane = root
            .entry("file_pane")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !pane.is_object() {
            *pane = Value::Object(serde_json::Map::new());
        }
        if let Some(pane) = pane.as_object_mut() {
            pane.insert("comment_mode".to_owned(), Value::from(on));
        }
    });
    if let Err(error) = written {
        tracing::warn!(%error, "the comment mode could not be kept");
    }
}

/// What the comment button shows and what typing does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommentMode {
    /// "Comments Hidden": no comment shows, and typing edits the file.
    Hidden,
    /// The comments show, and typing edits the file.
    #[default]
    Shown,
    /// "Comment Mode On": the comments show, and typing adds a comment.
    On,
}

impl CommentMode {
    const fn of(shown: bool, on: bool) -> Self {
        match (shown, on) {
            (false, _) => Self::Hidden,
            (true, false) => Self::Shown,
            (true, true) => Self::On,
        }
    }

    /// The button's title, tooltip and icon.
    pub const fn button(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Hidden => (
                COMMENTS_HIDDEN,
                COMMENTS_HIDDEN_TOOLTIP,
                COMMENT_HIDDEN_ICON,
            ),
            Self::Shown => (
                COMMENT_MODE_OFF,
                COMMENT_MODE_OFF_TOOLTIP,
                COMMENT_OUTLINED_ICON,
            ),
            Self::On => (
                COMMENT_MODE_ON,
                COMMENT_MODE_ON_TOOLTIP,
                COMMENT_FILLED_ICON,
            ),
        }
    }
}

/// The tab's comments: whether they show, the thread's view that holds them, and their cards in
/// the editor.
#[derive(Default)]
pub(super) struct Comments {
    hidden: bool,
    view: Option<WeakEntity<ThreadView>>,
    blocks: Vec<CustomBlockId>,
    laid_out: Vec<(String, u32, u32, bool)>,
    options: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    /// The tab's width in the last frame, which the cards fit.
    width: std::rc::Rc<std::cell::Cell<Pixels>>,
}

impl FileTab {
    /// The comment button's state: the tab's comments hidden, or shown in the window's mode.
    pub fn comment_mode(&self, cx: &App) -> CommentMode {
        CommentMode::of(!self.comments.hidden, comment_mode_on(cx))
    }

    /// Follows the window's comment mode.
    pub(super) fn observe_comment_mode(cx: &mut Context<Self>) -> Subscription {
        cx.observe_global::<FileCommentMode>(|_, cx| cx.notify())
    }

    /// The comments' options menu, while open.
    pub fn comment_options(&self) -> Option<&Entity<ContextMenu>> {
        self.comments.options.as_ref().map(|(menu, _, _)| menu)
    }

    /// The thread's view, whose comments the tab shows and joins.
    pub(crate) fn set_comment_view(
        &mut self,
        view: Option<WeakEntity<ThreadView>>,
        cx: &mut Context<Self>,
    ) {
        self.comments.view = view;
        self.sync_comments(cx);
    }

    fn set_comments_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.comments.hidden != hidden {
            self.comments.hidden = hidden;
            self.sync_comments(cx);
            cx.notify();
        }
    }

    /// A click on the comment button and ⌘⌥C, as the reference's `toggle_editor_comment_mode`:
    /// hidden comments show in the comment mode; shown ones keep showing as the mode turns on or
    /// off.
    pub fn toggle_comment_mode(&mut self, cx: &mut Context<Self>) {
        if self.comments.hidden {
            self.set_comments_hidden(false, cx);
            set_comment_mode_on(true, cx);
        } else {
            set_comment_mode_on(!comment_mode_on(cx), cx);
        }
        cx.notify();
    }

    /// ⌘⌥V: the tab's comments hide or show. Hiding them while writing one hands the focus to the
    /// file.
    pub fn toggle_comment_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = !self.comments.hidden;
        if hidden
            && let Some(editor) = self.editor()
            && editor.focus_handle(cx).contains_focused(window, cx)
        {
            window.focus(&editor.focus_handle(cx), cx);
        }
        self.set_comments_hidden(hidden, cx);
    }

    /// The file's cards: the comments on this file, not on its diff.
    fn file_cards(&self, cx: &App) -> Vec<FileCommentCard> {
        let (Some(view), Some(root)) = (
            self.comments.view.as_ref().and_then(WeakEntity::upgrade),
            self.file.root(),
        ) else {
            return Vec::new();
        };
        if self.is_recorded() {
            return Vec::new();
        }
        let root = root.to_string_lossy();
        let path = self.file.path.to_string_lossy();
        file_comment_cards(&view, cx)
            .into_iter()
            .filter(|card| {
                card.excerpt.diff.is_none()
                    && card.excerpt.root == root
                    && card.excerpt.path == path
            })
            .collect()
    }

    /// Lays the cards out in a new editor, as when the file was read.
    pub(super) fn reset_comment_blocks(&mut self, cx: &mut Context<Self>) {
        self.comments.blocks.clear();
        self.comments.laid_out.clear();
        self.sync_comments(cx);
    }

    /// Lays the comments' cards out again under their lines when they changed.
    pub(crate) fn sync_comments(&mut self, cx: &mut Context<Self>) {
        let Content::Text { editor, buffer, .. } = &self.content else {
            return;
        };
        let cards = if self.comments.hidden {
            Vec::new()
        } else {
            self.file_cards(cx)
        };
        let width = self.card_width();
        let laid_out: Vec<_> = cards.iter().map(|card| card.signature(width, cx)).collect();
        if laid_out == self.comments.laid_out {
            return;
        }
        self.comments.laid_out = laid_out;
        let (editor, buffer) = (editor.clone(), buffer.clone());
        let old = std::mem::take(&mut self.comments.blocks);
        let (offsets, targets) = {
            let buffer = buffer.read(cx);
            let max_row = buffer.max_point().row;
            let offset = |point: trama_core::TextPoint| {
                let row = point.line.saturating_sub(1).min(max_row);
                let column = point.column.saturating_sub(1).min(buffer.line_len(row));
                buffer.point_to_offset(Point::new(row, column))
            };
            let offsets: Vec<usize> = cards
                .iter()
                .map(|card| {
                    let row = last_row(&card.excerpt).min(max_row);
                    buffer.point_to_offset(Point::new(row, buffer.line_len(row)))
                })
                .collect();
            let targets: Vec<std::ops::Range<usize>> = cards
                .iter()
                .map(|card| offset(card.excerpt.start)..offset(card.excerpt.end))
                .collect();
            (offsets, targets)
        };
        self.comments.blocks = editor.update(cx, |editor, cx| {
            editor.remove_blocks(old.into_iter().collect(), None, cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let blocks: Vec<_> = cards
                .into_iter()
                .zip(offsets)
                .map(|(card, offset)| {
                    let anchor = snapshot.anchor_before(MultiBufferOffset(offset));
                    file_comment_block(anchor, card.card, width, cx)
                })
                .collect();
            // The excerpts are underlined on the comments' tint, as in the transcript.
            editor.clear_highlights(COMMENTED, cx);
            let anchors: Vec<_> = targets
                .into_iter()
                .filter(|range| !range.is_empty())
                .map(|range| {
                    snapshot.anchor_after(MultiBufferOffset(range.start))
                        ..snapshot.anchor_before(MultiBufferOffset(range.end))
                })
                .collect();
            if !anchors.is_empty() {
                editor.highlight_text(COMMENTED, anchors, commented_style(), cx);
            }
            editor.insert_blocks(blocks, None, cx)
        });
    }

    /// The width of the cards: the tab's, past the line numbers, up to the transcript's cards.
    fn card_width(&self) -> Pixels {
        let width = self.comments.width.get();
        let width = if width > px(0.) { width } else { px(640.) };
        card_width(width - px(88.))
    }

    /// Measures the tab's width, and lays the cards out again when it changed.
    pub(super) fn measure_comments(&self, cx: &Context<Self>) -> impl IntoElement {
        let (width, tab) = (self.comments.width.clone(), cx.entity().downgrade());
        gpui::canvas(
            move |bounds, _, cx| {
                if (width.get() - bounds.size.width).abs() > px(1.) {
                    width.set(bounds.size.width);
                    cx.defer(move |cx| {
                        tab.update(cx, Self::sync_comments).ok();
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// ⌥⌘M, and typing in the comment mode: a comment on the selection, with `typed` written;
    /// without a selection, on the caret's paragraph. The comments show.
    pub fn add_comment(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view), Some(root)) = (
            self.comments.view.as_ref().and_then(WeakEntity::upgrade),
            self.file.root(),
        ) else {
            return;
        };
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        if self.is_recorded() {
            return;
        }
        let (text, mut selected) = selection(&editor, cx);
        if selected.is_empty() {
            selected = trama_core::comment::paragraph_at(&text, selected.start);
        }
        let (excerpt, quote) = FileExcerpt::of_file(
            root.to_string_lossy(),
            self.file.path.to_string_lossy(),
            &text,
            selected,
        );
        self.set_comments_hidden(false, cx);
        view.update(cx, |view, cx| {
            view.comment_on_file(excerpt, quote, typed, window, cx);
        });
    }

    /// Opens a comment when the person types in the comment mode, before the editor takes the key.
    pub(super) fn intercept_comment_typing(cx: &mut Context<Self>) -> Subscription {
        let tab = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
            let keystroke = &event.keystroke;
            let modifiers = keystroke.modifiers;
            if modifiers.platform || modifiers.control || modifiers.function || modifiers.alt {
                return;
            }
            let Some(typed) = keystroke.key_char.clone() else {
                return;
            };
            tab.update(cx, |tab, cx| {
                if tab.comment_mode(cx) != CommentMode::On {
                    return;
                }
                let Some(editor) = tab.editor().cloned() else {
                    return;
                };
                if !editor.focus_handle(cx).is_focused(window) {
                    return;
                }
                cx.stop_propagation();
                tab.add_comment(&typed, window, cx);
            })
            .ok();
        })
    }

    pub(super) fn render_comment_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let mode = self.comment_mode(cx);
        let (title, tooltip, icon) = mode.button();
        let selector = match mode {
            CommentMode::Hidden => "toggle-comment-mode-hidden",
            CommentMode::Shown => "toggle-comment-mode-off",
            CommentMode::On => "toggle-comment-mode-on",
        };
        let icon_color = match mode {
            CommentMode::Hidden => Color::Muted,
            CommentMode::Shown | CommentMode::On => Color::Custom(color(style::ACTIVE_ICON)),
        };
        div()
            .debug_selector(|| "toggle-comment-mode".to_owned())
            .child(
                div().debug_selector(move || selector.to_owned()).child(
                    ButtonLike::new("toggle-comment-mode")
                        .child(
                            Icon::from_path(icon)
                                .size(IconSize::Small)
                                .color(icon_color),
                        )
                        .tooltip(move |_, cx| {
                            Tooltip::with_meta(title, Some(&ToggleCommentMode), tooltip, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_comment_mode(cx)))
                        .on_right_click(cx.listener(
                            |this, event: &gpui::ClickEvent, window, cx| {
                                this.deploy_comment_options(event.position(), window, cx);
                            },
                        )),
                ),
            )
    }

    /// The right click's options, as the reference's `comment-options`.
    pub fn deploy_comment_options(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = cx.entity().downgrade();
        let mode = self.comment_mode(cx);
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            let (comment_mode, visibility) = (tab.clone(), tab.clone());
            menu.toggleable_entry(
                COMMENT_MODE,
                mode == CommentMode::On,
                ui::IconPosition::Start,
                Some(Box::new(ToggleCommentMode)),
                move |_, cx| {
                    comment_mode.update(cx, Self::toggle_comment_mode).ok();
                },
            )
            .entry(
                if mode == CommentMode::Hidden {
                    SHOW_COMMENTS
                } else {
                    HIDE_COMMENTS
                },
                Some(Box::new(ToggleCommentVisibility)),
                move |window, cx| {
                    visibility
                        .update(cx, |tab, cx| tab.toggle_comment_visibility(window, cx))
                        .ok();
                },
            )
        });
        let subscription = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
            this.comments.options = None;
            cx.notify();
        });
        window.focus(&menu.focus_handle(cx), cx);
        self.comments.options = Some((menu, position, subscription));
        cx.notify();
    }

    /// The options menu where the right click was.
    pub(super) fn render_comment_options(&self) -> Option<impl IntoElement> {
        self.comments.options.as_ref().map(|(menu, position, _)| {
            gpui::deferred(
                gpui::anchored()
                    .position(*position)
                    .anchor(gpui::Anchor::TopLeft)
                    .child(menu.clone()),
            )
            .with_priority(3)
        })
    }
}

/// The row, from zero, of the line where the excerpt's selection ends.
const fn last_row(excerpt: &FileExcerpt) -> u32 {
    let end = excerpt.end;
    let line = if end.column == 1 && end.line > excerpt.start.line {
        end.line - 1
    } else {
        end.line
    };
    line.saturating_sub(1)
}

/// The editor's text and its newest selection, in bytes.
fn selection(editor: &Entity<Editor>, cx: &App) -> (String, std::ops::Range<usize>) {
    use editor::ToOffset as _;
    let editor = editor.read(cx);
    let snapshot = editor.buffer().read(cx).snapshot(cx);
    let selection = editor.selections.newest_anchor();
    let range = selection.start.to_offset(&snapshot).0..selection.end.to_offset(&snapshot).0;
    (snapshot.text(), range)
}
