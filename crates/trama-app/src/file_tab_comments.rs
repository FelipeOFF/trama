//! The comments of a file tab (#208, L138), as the reference's `OpenFile`: the comment button of
//! the bar has three states, "Comments Hidden", the comments shown while typing edits the file
//! ("Comment Mode Off"), and "Comment Mode On", where typing adds a comment on the selection. A
//! click on the button, as ⌘⌥C, shows the hidden comments in the comment mode, or else enters the
//! mode or leaves it, as the reference's `toggle_editor_comment_mode`; ⌘⌥V shows or hides the
//! tab's comments; a right click offers "Show Comments" or "Hide Comments". ⌥⌘M comments on the
//! selection, or infers a target from the syntax at the caret.
//!
//! Whether the comments show is local to the tab. The workspace keeps the mode in
//! `file_pane.comment_mode` (L201).
//!
//! A comment joins the thread's stack of comments not sent (#196); its card, and the card of a
//! delivered comment with the agent's replies, show under the line where its excerpt ends.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use editor::{
    Anchor, Bias, Editor, MultiBufferOffset, MultiBufferSnapshot, ToOffset as _,
    display_map::CustomBlockId,
};
use gpui::{
    DismissEvent, Entity, Focusable as _, Global, KeystrokeEvent, Subscription, WeakEntity,
};
use language::Point;
use serde_json::Value;
use trama_core::{CommentId, FileExcerpt, TextPoint};
use trama_runtime::{Settings, SettingsScope, edit_settings_file};
use ui::{ButtonLike, ContextMenu, Tooltip, prelude::*};

use super::{Content, FileTab};
use crate::assets::{COMMENT_FILLED_ICON, COMMENT_HIDDEN_ICON, COMMENT_OUTLINED_ICON};
use crate::style::{self, color};
use crate::thread_view::{
    FileCommentCard, FileCommentLayout, ThreadView, card_width, commented_style,
    file_comment_block, file_comment_cards,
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
pub const SHOW_COMMENTS: &str = "Show Comments";
pub const HIDE_COMMENTS: &str = "Hide Comments";

/// The highlight of the excerpts with comments, past the keys of the rendered Markdown.
const COMMENTED: editor::HighlightKey = editor::HighlightKey::ConsoleAnsiHighlight(8);

/// The setting that keeps the comment mode.
const COMMENT_MODE_KEY: &str = "file_pane.comment_mode";

#[derive(Default)]
struct FileCommentModes {
    workspaces: HashMap<PathBuf, bool>,
    without_workspace: bool,
}

impl Global for FileCommentModes {}

/// Reads the comment mode the first time a file opens in this workspace.
pub(super) fn load_comment_mode(workspace: Option<&Path>, cx: &mut App) {
    let Some(workspace) = workspace else {
        return;
    };
    if cx
        .try_global::<FileCommentModes>()
        .is_some_and(|modes| modes.workspaces.contains_key(workspace))
    {
        return;
    }
    let on = Settings::load([(
        SettingsScope::Workspace,
        workspace.join(".trama/settings.json"),
    )])
    .and_then(|settings| settings.get::<bool>(COMMENT_MODE_KEY))
    .unwrap_or_else(|error| {
        tracing::warn!(%error, "the comment mode setting could not be read; it stays off");
        None
    })
    .unwrap_or(false);
    cx.default_global::<FileCommentModes>()
        .workspaces
        .insert(workspace.to_path_buf(), on);
}

fn comment_mode_on(workspace: Option<&Path>, cx: &App) -> bool {
    cx.try_global::<FileCommentModes>()
        .is_some_and(|modes| match workspace {
            Some(workspace) => modes.workspaces.get(workspace).copied().unwrap_or_default(),
            None => modes.without_workspace,
        })
}

fn set_comment_mode_on(workspace: Option<&Path>, on: bool, cx: &mut App) {
    let Some(workspace) = workspace else {
        cx.default_global::<FileCommentModes>().without_workspace = on;
        return;
    };
    if comment_mode_on(Some(workspace), cx) == on {
        return;
    }
    cx.default_global::<FileCommentModes>()
        .workspaces
        .insert(workspace.to_path_buf(), on);
    let file = workspace.join(".trama/settings.json");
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
    laid_out: Vec<FileCommentLayout>,
    anchors: HashMap<CommentId, CommentAnchors>,
    options: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    /// The tab's width in the last frame, which the cards fit.
    width: std::rc::Rc<std::cell::Cell<Pixels>>,
}

#[derive(Clone)]
struct CommentAnchors {
    block: Anchor,
    selection: Option<Range<Anchor>>,
}

impl CommentAnchors {
    fn capture(
        excerpt: &FileExcerpt,
        buffer: &language::Buffer,
        shown: &MultiBufferSnapshot,
    ) -> Self {
        let max_row = buffer.max_point().row;
        let offset = |point: TextPoint| {
            let row = point.line.saturating_sub(1).min(max_row);
            let column = point.column.saturating_sub(1).min(buffer.line_len(row));
            let point = buffer.clip_point(Point::new(row, column), Bias::Left);
            MultiBufferOffset(buffer.point_to_offset(point))
        };
        let start = offset(excerpt.start);
        let end = offset(excerpt.end);
        let row = last_row(excerpt).min(max_row);
        let line_end =
            MultiBufferOffset(buffer.point_to_offset(Point::new(row, buffer.line_len(row))));
        Self {
            block: shown.anchor_before(line_end),
            selection: (start < end).then(|| shown.anchor_after(start)..shown.anchor_before(end)),
        }
    }
}

impl FileTab {
    fn comment_workspace(&self) -> Option<&Path> {
        self.disk
            .as_ref()
            .and_then(|disk| disk.workspace.as_deref())
    }

    /// The comment button's state: the tab's comments hidden, or shown in the workspace's mode.
    pub fn comment_mode(&self, cx: &App) -> CommentMode {
        CommentMode::of(
            !self.comments.hidden,
            comment_mode_on(self.comment_workspace(), cx),
        )
    }

    /// Follows the workspace's comment mode.
    pub(super) fn observe_comment_mode(cx: &mut Context<Self>) -> Subscription {
        cx.observe_global::<FileCommentModes>(|_, cx| cx.notify())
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
        let on = self.comment_mode(cx) != CommentMode::On;
        self.set_comments_hidden(false, cx);
        set_comment_mode_on(self.comment_workspace(), on, cx);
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
        self.comments.anchors.clear();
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
        let snapshot = editor.read(cx).buffer().read(cx).snapshot(cx);
        let buffer = buffer.read(cx);
        let placed: Vec<_> = cards
            .into_iter()
            .map(|card| {
                let capture = || CommentAnchors::capture(&card.excerpt, buffer, &snapshot);
                let anchors = match card.id {
                    Some(id) => self
                        .comments
                        .anchors
                        .entry(id)
                        .or_insert_with(capture)
                        .clone(),
                    None => capture(),
                };
                (card.card, anchors)
            })
            .collect();
        self.comments.blocks = editor.update(cx, |editor, cx| {
            editor.remove_blocks(old.into_iter().collect(), None, cx);
            // The excerpts are underlined on the comments' tint, as in the transcript.
            editor.clear_highlights(COMMENTED, cx);
            let (blocks, anchors): (Vec<_>, Vec<_>) = placed
                .into_iter()
                .map(|(card, anchors)| {
                    (
                        file_comment_block(anchors.block, card, width, cx),
                        anchors.selection,
                    )
                })
                .unzip();
            let anchors: Vec<_> = anchors.into_iter().flatten().collect();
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
    /// without a selection, on the target inferred at the caret. The comments show.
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
        let (text, selected) = selection(&editor, cx);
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
        let hidden = self.comments.hidden;
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.entry(
                if hidden { SHOW_COMMENTS } else { HIDE_COMMENTS },
                Some(Box::new(ToggleCommentVisibility)),
                move |window, cx| {
                    tab.update(cx, |tab, cx| tab.toggle_comment_visibility(window, cx))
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
fn selection(editor: &Entity<Editor>, cx: &App) -> (String, Range<usize>) {
    let editor = editor.read(cx);
    let snapshot = editor.buffer().read(cx).snapshot(cx);
    let selection = editor.selections.newest_anchor();
    let range = selection.start.to_offset(&snapshot).0..selection.end.to_offset(&snapshot).0;
    let text = snapshot.text();
    let range = if range.is_empty() {
        inferred_target(&snapshot, &text, range.start)
    } else {
        range
    };
    (text, range)
}

fn inferred_target(snapshot: &MultiBufferSnapshot, text: &str, caret: usize) -> Range<usize> {
    let paragraph = trama_core::comment::paragraph_at(text, caret);
    let node = snapshot
        .as_singleton()
        .and_then(|buffer| buffer.syntax_ancestor(caret..caret));
    let named = std::iter::successors(node, language::Node::parent).find(|node| {
        let range = node.byte_range();
        node.is_named()
            && !node.is_error()
            && !range.is_empty()
            && paragraph.start <= range.start
            && range.end <= paragraph.end
            && range.start <= caret
            && caret <= range.end
    });
    if let Some(node) = named {
        let range = node.byte_range();
        // Keep the parentheses of a bare call together with its identifier.
        if let Some(parent) = node.parent()
            && parent.start_byte() == range.start
            && parent.end_byte() <= paragraph.end
            && text.get(range.end..parent.end_byte()) == Some("()")
        {
            return parent.byte_range();
        }
        return range;
    }
    let start = text[..caret].rfind('\n').map_or(0, |index| index + 1);
    let end = text[caret..]
        .find('\n')
        .map_or(text.len(), |index| caret + index);
    let line = &text[start..end];
    let trimmed = line.trim();
    let start = start + line.len() - line.trim_start().len();
    start..start + trimmed.len()
}
