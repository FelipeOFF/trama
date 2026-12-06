//! The file pane (#200): the column between the thread and the right-side drawer where files open
//! in tabs, as the reference's `Pane`, with the tabs in the title bar's strip (image 7).
//!
//! A file opens in a tab, or activates the tab that already has it. The tab's menu closes as the
//! reference's `build_tab_context_menu`; the splits of its first entries come with #201, as the
//! zoom and split buttons right of the tabs. ⌘W closes the active tab while the focus is in the
//! pane (the `FileViewer` context) and archives the thread outside it.

use std::path::PathBuf;

use gpui::{
    Action as _, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription,
    WeakEntity, Window,
};
use ui::{ContextMenu, Tooltip, prelude::*, right_click_menu};

use crate::file_tab::{DisplayOptions, FileRef, FileTab};
use crate::style::{self, color};
use crate::window::TITLE_BAR_HEIGHT;
use crate::{
    CloseAllTabs, CloseFile, CloseOtherTabs, CloseTabsToTheLeft, CloseTabsToTheRight,
    ToggleRightSidebar,
};

/// The key context of the pane, as the reference's.
pub const FILE_VIEWER_CONTEXT: &str = "FileViewer";

/// The tab menu's entries, as the reference's.
pub const SPLIT_LEFT: &str = "Split Left";
pub const SPLIT_RIGHT: &str = "Split Right";
pub const SPLIT_UP: &str = "Split Up";
pub const SPLIT_DOWN: &str = "Split Down";
pub const CLOSE: &str = "Close";
pub const CLOSE_OTHERS: &str = "Close Others";
pub const CLOSE_LEFT: &str = "Close Left";
pub const CLOSE_RIGHT: &str = "Close Right";
pub const CLOSE_ALL: &str = "Close All";

/// What the pane tells the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePaneEvent {
    /// The last tab closed: the pane hides, and the focus goes back to the window.
    Emptied,
}

/// The pane: its tabs, in order, and the active one.
pub struct FilePane {
    tabs: Vec<Entity<FileTab>>,
    active: usize,
    /// The instance's settings file, with the display options' defaults.
    settings: PathBuf,
    /// Whether the title bar ends with the drawer's toggle, when the drawer is hidden.
    drawer_toggle: bool,
    focus: FocusHandle,
    observers: Vec<Subscription>,
}

impl std::fmt::Debug for FilePane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilePane")
            .field("tabs", &self.tabs.len())
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<FilePaneEvent> for FilePane {}

impl Focusable for FilePane {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.active_tab()
            .map_or_else(|| self.focus.clone(), |tab| tab.focus_handle(cx))
    }
}

impl FilePane {
    pub fn new(settings: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            settings,
            drawer_toggle: false,
            focus: cx.focus_handle(),
            observers: Vec::new(),
        }
    }

    /// Whether the pane has no tab, and so does not show.
    pub const fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The index of the active tab.
    pub fn active_index(&self) -> Option<usize> {
        (!self.tabs.is_empty()).then_some(self.active)
    }

    /// The active tab.
    pub fn active_tab(&self) -> Option<&Entity<FileTab>> {
        self.tabs.get(self.active)
    }

    /// The files of the tabs, in order.
    pub fn files(&self, cx: &App) -> Vec<FileRef> {
        self.tabs
            .iter()
            .map(|tab| tab.read(cx).file().clone())
            .collect()
    }

    pub(crate) const fn set_drawer_toggle(&mut self, shown: bool) {
        self.drawer_toggle = shown;
    }

    /// Opens the file in a new tab, or activates the tab that has it, and goes to the row, counted
    /// from zero. The tab takes the focus.
    pub fn open(
        &mut self,
        file: FileRef,
        row: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.index_of(&file, cx) {
            if let Some(row) = row {
                self.tabs[index].update(cx, |tab, cx| tab.go_to_row(row, window, cx));
            }
            self.activate(index, window, cx);
            return;
        }
        let options = DisplayOptions::load(&self.settings);
        let tab = cx.new(|cx| FileTab::new(file, row, options, window, cx));
        self.push(tab, window, cx);
    }

    /// Opens a tab that shows only the message, as for a link to a checkout the thread does not
    /// have.
    pub fn open_failed(
        &mut self,
        file: FileRef,
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.index_of(&file, cx) {
            self.activate(index, window, cx);
            return;
        }
        let options = DisplayOptions::load(&self.settings);
        let tab = cx.new(|cx| FileTab::failed(file, message, options, cx));
        self.push(tab, window, cx);
    }

    fn index_of(&self, file: &FileRef, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.read(cx).file() == file)
    }

    fn push(&mut self, tab: Entity<FileTab>, window: &mut Window, cx: &mut Context<Self>) {
        self.observers
            .push(cx.observe(&tab, |_, _, cx| cx.notify()));
        self.tabs.push(tab);
        self.activate(self.tabs.len() - 1, window, cx);
    }

    /// Activates the tab, with the focus in it. The Project panel's selection does not follow
    /// (L153): only opening a file moves it.
    pub fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        self.active = index;
        window.focus(&tab.focus_handle(cx), cx);
        cx.notify();
    }

    /// "Close": closes the tab; the one to its right becomes active, or the one to its left.
    pub fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let focused = self.contains_focus(window, cx);
        self.tabs.remove(index);
        drop(self.observers.remove(index));
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.closed(focused, window, cx);
    }

    /// "Close Others": keeps only the tab.
    pub fn close_others(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let focused = self.contains_focus(window, cx);
        self.tabs = vec![self.tabs.remove(index)];
        self.observers = vec![self.observers.remove(index)];
        self.active = 0;
        self.closed(focused, window, cx);
    }

    /// "Close Left": closes the tabs left of the tab.
    pub fn close_left(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let focused = self.contains_focus(window, cx);
        self.tabs.drain(..index);
        self.observers.drain(..index);
        self.active = self.active.saturating_sub(index);
        self.closed(focused, window, cx);
    }

    /// "Close Right": closes the tabs right of the tab.
    pub fn close_right(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let focused = self.contains_focus(window, cx);
        self.tabs.truncate(index + 1);
        self.observers.truncate(index + 1);
        self.active = self.active.min(index);
        self.closed(focused, window, cx);
    }

    /// "Close All".
    pub fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.contains_focus(window, cx);
        self.tabs.clear();
        self.observers.clear();
        self.active = 0;
        self.closed(focused, window, cx);
    }

    fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn closed(&self, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            cx.emit(FilePaneEvent::Emptied);
        } else if focused {
            let focus = self.focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn with_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: fn(&mut Self, usize, &mut Window, &mut Context<Self>),
    ) {
        if let Some(index) = self.active_index() {
            close(self, index, window, cx);
        }
    }

    fn render_tab(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
        let tab = self.tabs[index].read(cx);
        let title = tab.title();
        let path = tab.file().path.display().to_string();
        let active = index == self.active;
        let pane = cx.entity().downgrade();
        let selector = format!("file-tab-{path}");
        let group = SharedString::from(format!("file-tab-{index}"));
        right_click_menu(("file-tab-context-menu", index))
            .trigger({
                let pane = pane.clone();
                move |_, _, _| {
                    let close_pane = pane.clone();
                    let close_selector = format!("close-tab-{path}");
                    h_flex()
                        .id(("file-tab", index))
                        .debug_selector(move || selector)
                        .group(group.clone())
                        .h_full()
                        .pl_3()
                        .pr_1()
                        .gap_1()
                        .flex_none()
                        .cursor_pointer()
                        .border_r_1()
                        .border_color(color(style::BORDER_VARIANT))
                        .bg(color(if active {
                            style::CONTENT_BACKGROUND
                        } else {
                            style::TITLE_BAR_BACKGROUND
                        }))
                        .child(Label::new(title).size(LabelSize::Small).color(if active {
                            Color::Default
                        } else {
                            Color::Muted
                        }))
                        .when(active, |this| {
                            this.child(
                                div().debug_selector(move || format!("file-tab-{path}-active")),
                            )
                        })
                        .child(
                            div()
                                .debug_selector(move || close_selector)
                                .invisible()
                                .group_hover(group, Styled::visible)
                                .child(
                                    IconButton::new(("close-tab", index), IconName::Close)
                                        .icon_size(IconSize::XSmall)
                                        .icon_color(Color::Muted)
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            close_pane
                                                .update(cx, |pane, cx| {
                                                    pane.close(index, window, cx);
                                                })
                                                .ok();
                                        }),
                                ),
                        )
                        .on_click(move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.activate(index, window, cx))
                                .ok();
                        })
                }
            })
            .menu(move |window, cx| tab_context_menu(pane.clone(), index, window, cx))
    }

    fn render_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let tabs = (0..self.tabs.len())
            .map(|index| self.render_tab(index, cx).into_any_element())
            .collect::<Vec<_>>();
        h_flex()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_none()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .id("file-tabs")
                    .debug_selector(|| "file-tabs".to_owned())
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                h_flex()
                    .h_full()
                    .flex_none()
                    .px_2()
                    .gap_1()
                    .border_l_1()
                    .border_color(color(style::BORDER_VARIANT))
                    // The zoom and the splits come with #201.
                    .child(
                        div().debug_selector(|| "file-zoom".to_owned()).child(
                            IconButton::new("file-zoom", IconName::Maximize)
                                .icon_size(IconSize::Small)
                                .icon_color(Color::Muted)
                                .disabled(true)
                                .tooltip(Tooltip::text("Zoom In")),
                        ),
                    )
                    .child(
                        div().debug_selector(|| "split-pane-menu".to_owned()).child(
                            IconButton::new("split-pane-menu", IconName::Split)
                                .icon_size(IconSize::Small)
                                .icon_color(Color::Muted)
                                .disabled(true)
                                .tooltip(Tooltip::text("Split Pane")),
                        ),
                    )
                    .when(self.drawer_toggle, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "toggle-right-sidebar".to_owned())
                                .child(
                                    IconButton::new(
                                        "toggle-right-sidebar",
                                        IconName::ThreadsSidebarRightClosed,
                                    )
                                    .icon_size(IconSize::Small)
                                    .icon_color(Color::Muted)
                                    .tooltip(Tooltip::text("Toggle Right Sidebar"))
                                    .on_click(
                                        |_, window, cx| {
                                            window.dispatch_action(
                                                ToggleRightSidebar.boxed_clone(),
                                                cx,
                                            );
                                        },
                                    ),
                                ),
                        )
                    }),
            )
    }
}

/// The tab's menu, as the reference's `build_tab_context_menu`. The splits come with #201.
pub fn tab_context_menu(
    pane: WeakEntity<FilePane>,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    ContextMenu::build(window, cx, move |menu, _, _| {
        let entry =
            |label: &'static str,
             action: Box<dyn gpui::Action>,
             close: fn(&mut FilePane, usize, &mut Window, &mut Context<FilePane>)| {
                let pane = pane.clone();
                ui::ContextMenuEntry::new(label)
                    .action(action)
                    .handler(move |window, cx| {
                        pane.update(cx, |pane, cx| close(pane, index, window, cx))
                            .ok();
                    })
            };
        let close_all = pane.clone();
        menu.item(ui::ContextMenuEntry::new(SPLIT_LEFT).disabled(true))
            .item(ui::ContextMenuEntry::new(SPLIT_RIGHT).disabled(true))
            .item(ui::ContextMenuEntry::new(SPLIT_UP).disabled(true))
            .item(ui::ContextMenuEntry::new(SPLIT_DOWN).disabled(true))
            .separator()
            .item(entry(CLOSE, Box::new(CloseFile), FilePane::close))
            .item(entry(
                CLOSE_OTHERS,
                Box::new(CloseOtherTabs),
                FilePane::close_others,
            ))
            .item(entry(
                CLOSE_LEFT,
                Box::new(CloseTabsToTheLeft),
                FilePane::close_left,
            ))
            .item(entry(
                CLOSE_RIGHT,
                Box::new(CloseTabsToTheRight),
                FilePane::close_right,
            ))
            .separator()
            .item(
                ui::ContextMenuEntry::new(CLOSE_ALL)
                    .action(Box::new(CloseAllTabs))
                    .handler(move |window, cx| {
                        close_all
                            .update(cx, |pane, cx| pane.close_all(window, cx))
                            .ok();
                    }),
            )
    })
}

impl Render for FilePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "file-pane".to_owned())
            .key_context(FILE_VIEWER_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CloseFile, window, cx| {
                this.with_active(window, cx, Self::close);
            }))
            .on_action(cx.listener(|this, _: &CloseOtherTabs, window, cx| {
                this.with_active(window, cx, Self::close_others);
            }))
            .on_action(cx.listener(|this, _: &CloseTabsToTheLeft, window, cx| {
                this.with_active(window, cx, Self::close_left);
            }))
            .on_action(cx.listener(|this, _: &CloseTabsToTheRight, window, cx| {
                this.with_active(window, cx, Self::close_right);
            }))
            .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| {
                this.close_all(window, cx);
            }))
            .size_full()
            .bg(color(style::CONTENT_BACKGROUND))
            .child(self.render_title_bar(cx))
            .children(
                self.active_tab()
                    .map(|tab| div().flex_1().min_h_0().child(tab.clone())),
            )
    }
}
