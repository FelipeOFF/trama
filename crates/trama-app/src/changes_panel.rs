//! The Changes panel of the right-side drawer (#206, L152), as the reference's `changes_panel`.
//!
//! It shows only the files the thread changed against its comparison base, in a tree of folders that
//! collapse, each file with the lines added and deleted. A click on a file opens it in the diff
//! tab; on a folder, it collapses or expands. The file menu opens, reveals or copies its path. Without a
//! changed file the panel says "No changes", and a diff that could not be read, "Diff contents
//! could not be loaded". With the focus, the keys of the reference's `ChangesPanel` context move
//! over the rows.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use file_icons::FileIcons;
use gpui::{
    ClipboardItem, Entity, FocusHandle, Focusable, ScrollStrategy, Subscription,
    UniformListScrollHandle, deferred, uniform_list,
};
use trama_core::CheckoutId;
use trama_runtime::LineCounts;
use ui::{ContextMenu, prelude::*};

use crate::changes_tree::{self, Row, RowKind};
use crate::file_tab::FileRef;
use crate::style::{self, color};
use crate::thread_changes::{self, Loaded, ThreadChanges};
use crate::{
    CollapseSelectedChange, ExpandSelectedChange, OpenChange, SelectFirstChange, SelectLastChange,
    SelectNextChange, SelectPrevChange,
};

/// The key context of the panel, as the reference's.
pub const CHANGES_PANEL_CONTEXT: &str = "ChangesPanel";

const ROW_HEIGHT: f32 = 24.0;
const INDENT: f32 = 15.0;
const LEFT_PADDING: f32 = 8.0;
const ICON_SIZE: f32 = 14.0;

/// A changed file the panel opens in the diff tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenChangeEvent {
    pub checkout: CheckoutId,
    pub path: PathBuf,
}

/// The panel, for the changes of the thread the window shows.
pub struct ChangesPanel {
    changes: Option<Entity<ThreadChanges>>,
    observer: Option<Subscription>,
    visible: bool,
    /// The folders collapsed, by project and path.
    collapsed: HashSet<(CheckoutId, PathBuf)>,
    rows: Vec<Row>,
    /// The selected row, by project and path.
    selected: Option<(CheckoutId, PathBuf)>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    context_menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
}

impl gpui::EventEmitter<OpenChangeEvent> for ChangesPanel {}
impl gpui::EventEmitter<FileRef> for ChangesPanel {}

/// ⎋ in the panel, as the reference's `menu::Cancel`: the focus goes back to the thread.
impl gpui::EventEmitter<gpui::DismissEvent> for ChangesPanel {}

impl Focusable for ChangesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl std::fmt::Debug for ChangesPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangesPanel")
            .field("rows", &self.rows)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl ChangesPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            changes: None,
            observer: None,
            visible: false,
            collapsed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            context_menu: None,
        }
    }

    /// Shows the changes of a thread, or nothing without a thread.
    pub fn set_changes(&mut self, changes: Option<Entity<ThreadChanges>>, cx: &mut Context<Self>) {
        if self.changes == changes {
            return;
        }
        if self.visible
            && let Some(old) = &self.changes
        {
            old.update(cx, |old, cx| old.set_showing(false, cx));
        }
        self.observer = changes
            .as_ref()
            .map(|changes| cx.observe(changes, |this, _, cx| this.rebuild(cx)));
        self.changes = changes;
        self.selected = None;
        self.collapsed.clear();
        self.scroll = UniformListScrollHandle::new();
        if self.visible
            && let Some(new) = &self.changes
        {
            new.update(cx, |new, cx| new.set_showing(true, cx));
        }
        self.rebuild(cx);
    }

    /// Whether the drawer shows the panel: while it does, the changes follow the disk.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(changes) = &self.changes {
            changes.update(cx, |changes, cx| changes.set_showing(visible, cx));
        }
    }

    /// The rows the panel shows.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The selected row, by project and path.
    pub fn selected(&self) -> Option<(CheckoutId, &Path)> {
        self.selected
            .as_ref()
            .map(|(checkout, path)| (*checkout, path.as_path()))
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows = self.changes.as_ref().map_or_else(Vec::new, |changes| {
            let changes = changes.read(cx);
            changes_tree::rows(&changes.projects(), &self.collapsed)
        });
        cx.notify();
    }

    fn selected_index(&self) -> Option<usize> {
        let (checkout, path) = self.selected.as_ref()?;
        self.rows
            .iter()
            .position(|row| row.checkout == *checkout && row.path == *path)
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).filter(|row| row.is_selectable()) else {
            return;
        };
        self.selected = Some((row.checkout, row.path.clone()));
        self.scroll.scroll_to_item(index, ScrollStrategy::Top);
        cx.notify();
    }

    /// A click on a row: a folder collapses or expands, and a file opens in the diff tab.
    pub fn click(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select_index(index, cx);
        self.open_selected(cx);
    }

    /// ↩, as the reference's `changes_panel::Open`: opens the selected file in the diff view, or
    /// toggles the selected folder's collapse state.
    fn open_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_index().map(|index| self.rows[index].clone()) else {
            return;
        };
        match row.kind {
            RowKind::File { .. } => cx.emit(OpenChangeEvent {
                checkout: row.checkout,
                path: row.path,
            }),
            RowKind::Dir { expanded, .. } => self.set_collapsed(&row, expanded, cx),
            RowKind::Project | RowKind::UnavailableProject { .. } => {}
        }
    }

    fn set_collapsed(&mut self, row: &Row, collapsed: bool, cx: &mut Context<Self>) {
        let key = (row.checkout, row.path.clone());
        if collapsed {
            self.collapsed.insert(key);
        } else {
            self.collapsed.remove(&key);
        }
        self.rebuild(cx);
    }

    /// ↓ and ↑: the next or the previous row, without going around.
    fn select_by(&mut self, forward: bool, cx: &mut Context<Self>) {
        let mut selectable = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.is_selectable());
        let next = match (self.selected_index(), forward) {
            (Some(at), true) => selectable.find(|(index, _)| *index > at),
            (Some(at), false) => selectable.rev().find(|(index, _)| *index < at),
            (None, _) => selectable.next(),
        };
        if let Some((index, _)) = next {
            self.select_index(index, cx);
        }
    }

    fn select_edge(&mut self, last: bool, cx: &mut Context<Self>) {
        let index = if last {
            self.rows.iter().rposition(Row::is_selectable)
        } else {
            self.rows.iter().position(Row::is_selectable)
        };
        if let Some(index) = index {
            self.select_index(index, cx);
        }
    }

    /// →, as the reference's `ExpandSelectedEntry`: expands the selected folder, or steps into it
    /// when it is already expanded.
    fn expand_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows[index].clone();
        match row.kind {
            RowKind::Dir {
                expanded: false, ..
            } => self.set_collapsed(&row, false, cx),
            RowKind::Dir { expanded: true, .. } | RowKind::Project
                if self
                    .rows
                    .get(index + 1)
                    .is_some_and(|next| next.depth > row.depth) =>
            {
                self.select_index(index + 1, cx);
            }
            _ => {}
        }
    }

    /// ←, as the reference's `CollapseSelectedEntry`: collapses the selected folder, or steps out
    /// to its parent when it is already collapsed.
    fn collapse_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows[index].clone();
        if matches!(row.kind, RowKind::Dir { expanded: true, .. }) {
            self.set_collapsed(&row, true, cx);
            return;
        }
        if let Some(parent) = self.rows[..index]
            .iter()
            .rposition(|above| above.depth < row.depth)
        {
            self.select_index(parent, cx);
        }
    }

    /// The file's context menu (L197).
    pub fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.get(index).filter(|row| row.is_file()) else {
            return;
        };
        let Some(project) = self.changes.as_ref().and_then(|changes| {
            changes
                .read(cx)
                .diff()?
                .projects
                .iter()
                .find(|project| project.checkout == row.checkout)
        }) else {
            return;
        };
        let path = project.root.join(&row.path);
        let file = FileRef::local(project.root.clone(), row.path.clone());
        self.select_index(index, cx);
        let focus = self.focus.clone();
        let panel = cx.weak_entity();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            let open = path.clone();
            let reveal = path.clone();
            menu.context(focus)
                .entry("Open File", None, move |_, cx| {
                    panel.update(cx, |_, cx| cx.emit(file.clone())).ok();
                })
                .entry("Open in Default App", None, move |_, cx| {
                    if let Ok(url) = url::Url::from_file_path(&open) {
                        cx.open_url(url.as_str());
                    }
                })
                .entry("Reveal in Finder", None, move |_, cx| {
                    crate::project_panel::reveal_in_file_manager(&reveal, cx);
                })
                .separator()
                .entry("Copy Path", None, move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        path.to_string_lossy().into_owned(),
                    ));
                })
        });
        window.focus(&menu.focus_handle(cx), cx);
        let dismissed = cx.subscribe_in(
            &menu,
            window,
            |this, menu, _: &gpui::DismissEvent, window, cx| {
                if menu.focus_handle(cx).contains_focused(window, cx) {
                    window.focus(&this.focus, cx);
                }
                this.context_menu = None;
                cx.notify();
            },
        );
        self.context_menu = Some((menu, position, dismissed));
        cx.notify();
    }

    /// The menu of a row, while it is open.
    pub fn context_menu(&self) -> Option<&Entity<ContextMenu>> {
        self.context_menu.as_ref().map(|(menu, ..)| menu)
    }

    /// The text the panel shows instead of rows, if any.
    pub fn state_text(&self, cx: &App) -> Option<&'static str> {
        let changes = self.changes.as_ref()?.read(cx);
        match changes.loaded() {
            Loaded::Resolving => None,
            Loaded::Failed(_) => Some(thread_changes::DIFF_UNREADABLE),
            Loaded::Ready(_) => match changes.only_error() {
                Some(error) => Some(thread_changes::error_text(error)),
                None => self.rows.is_empty().then_some(thread_changes::NO_CHANGES),
            },
        }
    }

    /// The detail under the state's text, as the reason the default branch is missing.
    fn state_detail(&self, cx: &App) -> Option<String> {
        let changes = self.changes.as_ref()?.read(cx);
        changes.only_error().and_then(thread_changes::error_detail)
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let selected = self.selected_index();
        range
            .filter_map(|index| {
                let row = self.rows.get(index)?;
                Some(render_row(row, index, selected == Some(index), cx))
            })
            .collect()
    }
}

fn indent(depth: usize) -> f32 {
    let depth = f32::from(u16::try_from(depth).unwrap_or(u16::MAX));
    INDENT.mul_add(depth, LEFT_PADDING)
}

fn row_icon(row: &Row, cx: &App) -> Option<SharedString> {
    match row.kind {
        RowKind::Project => FileIcons::get_folder_icon(true, &row.path, cx),
        RowKind::UnavailableProject { .. } => None,
        RowKind::Dir { expanded, .. } => FileIcons::get_folder_icon(expanded, &row.path, cx),
        RowKind::File { .. } => FileIcons::get_icon(&row.path, cx),
    }
}

/// The `+N −N` of a file, as the reference's `diff-stat`: the added lines in the theme's color of
/// created text and the deleted ones in its color of deleted text.
pub fn diff_stat(counts: LineCounts, selector: String) -> impl IntoElement {
    h_flex()
        .debug_selector(move || selector)
        .flex_none()
        .gap_1()
        .font_family(".ZedMono")
        .when(counts.added > 0 || counts.deleted == 0, |this| {
            this.child(
                Label::new(format!("+{}", counts.added))
                    .size(LabelSize::Small)
                    .color(Color::Created),
            )
        })
        .when(counts.deleted > 0, |this| {
            this.child(
                Label::new(format!("\u{2212}{}", counts.deleted))
                    .size(LabelSize::Small)
                    .color(Color::Deleted),
            )
        })
}

fn render_row(row: &Row, index: usize, selected: bool, cx: &Context<ChangesPanel>) -> AnyElement {
    if let RowKind::UnavailableProject { continuation } = row.kind {
        let selector = if continuation {
            "changes-unavailable-detail".to_owned()
        } else {
            format!(
                "changes-panel-state-{}",
                thread_changes::COMPARISON_UNAVAILABLE
            )
        };
        return h_flex()
            .debug_selector(move || selector)
            .h(px(ROW_HEIGHT))
            .pl(px(indent(row.depth)))
            .when(continuation, Styled::items_start)
            .when(!continuation, Styled::items_end)
            .child(
                Label::new(row.label.clone())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element();
    }
    let icon = row_icon(row, cx);
    let selector = format!("changes-entry-{}", row.path.display());
    let stat = match row.kind {
        RowKind::File { counts, .. } | RowKind::Dir { counts, .. } => {
            Some(diff_stat(counts, format!("{selector}-stat")))
        }
        RowKind::Project | RowKind::UnavailableProject { .. } => None,
    };
    h_flex()
        .id(("changes-entry", index))
        .debug_selector({
            let selector = selector.clone();
            move || selector
        })
        .relative()
        .h(px(ROW_HEIGHT))
        .w_full()
        .flex_none()
        .pl(px(indent(row.depth)))
        .pr_2()
        .gap_1p5()
        .cursor_pointer()
        .when(selected, |this| {
            let selector = format!("{selector}-selected");
            this.bg(color(style::ROW_SELECTED))
                .child(div().debug_selector(move || selector))
        })
        .when(!selected, |this| {
            this.hover(|this| this.bg(color(style::ROW_HOVER)))
        })
        .children(icon.map(|icon| {
            Icon::from_path(icon)
                .size(IconSize::Custom(rems_from_px(ICON_SIZE)))
                .color(Color::Muted)
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(color(if row.kind == RowKind::Project {
                    style::TEXT_MUTED
                } else {
                    style::TEXT
                }))
                .child(row.label.clone()),
        )
        .children(stat)
        .on_click(cx.listener(move |this, _, _, cx| this.click(index, cx)))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.deploy_context_menu(index, event.position, window, cx);
            }),
        )
        .into_any_element()
}

impl Render for ChangesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state_text(cx);
        let detail = self.state_detail(cx);
        let count = self.rows.len();
        v_flex()
            .id("changes-panel")
            .debug_selector(|| "changes-panel".to_owned())
            .key_context(CHANGES_PANEL_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNextChange, _, cx| this.select_by(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevChange, _, cx| this.select_by(false, cx)))
            .on_action(cx.listener(|this, _: &SelectFirstChange, _, cx| {
                this.select_edge(false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLastChange, _, cx| this.select_edge(true, cx)))
            .on_action(cx.listener(|this, _: &ExpandSelectedChange, _, cx| {
                this.expand_selected(cx);
            }))
            .on_action(cx.listener(|this, _: &CollapseSelectedChange, _, cx| {
                this.collapse_selected(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenChange, _, cx| this.open_selected(cx)))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(gpui::DismissEvent)))
            .on_click(cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
            .size_full()
            .py_1()
            .map(|this| match state {
                Some(text) => this.child(
                    v_flex()
                        .debug_selector(move || format!("changes-panel-state-{text}"))
                        .px_3()
                        .py_2()
                        .gap_1()
                        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                        .children(detail.map(|detail| {
                            Label::new(detail)
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                        })),
                ),
                None if count > 0 => this.child(
                    uniform_list(
                        "changes-panel-entries",
                        count,
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll)
                    .size_full(),
                ),
                None => this,
            })
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(
                    gpui::anchored()
                        .position(*position)
                        .anchor(gpui::Anchor::TopLeft)
                        .child(menu.clone()),
                )
                .with_priority(3)
            }))
    }
}
