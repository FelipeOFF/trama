//! The filter menu of the sidebar (#144, #172, L20): the reference's `thread-list-filter`, "Filter
//! Threads", on the header of the first section. It keeps each choice in `thread_list.*`.
//!
//! As print 25 of 28/11, the menu is short: "Filter by" with Projects, Owners, Subthreads and Tags,
//! then Group by and Sort by, then "Display" with the two limits and "Show Tag Names". Each row
//! but the last opens a submenu beside it, on click or hover, and shows the choice in effect on
//! its right. The reference also has Group by and Sort by in its settings window (L51).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnchoredPositionMode, Bounds, ClickEvent, Stateful, anchored, canvas, deferred, point,
    size,
};
use ui::prelude::*;

use super::tags::{NO_TAGS, manage_tags_entry};
use super::{HeaderMenu, Sidebar};
use crate::style::{self, color};
use crate::thread_list::{
    GroupBy, Owners, SortBy, SubthreadFilter, THREAD_LIMITS, limit_label, setting_text,
};

/// What the Projects submenu says when there is no project, as the reference.
pub const NO_VISIBLE_PROJECTS: &str = "No Visible Projects";

/// A row of the filter menu that opens a submenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterSubmenu {
    Projects,
    Owners,
    Subthreads,
    Tags,
    GroupBy,
    SortBy,
    ThreadsPerProject,
    SubthreadsPerThread,
}

impl FilterSubmenu {
    /// The id of the row, `filter-<name>`.
    const fn selector(self) -> &'static str {
        match self {
            Self::Projects => "filter-projects",
            Self::Owners => "filter-owners",
            Self::Subthreads => "filter-subthreads",
            Self::Tags => "filter-tags",
            Self::GroupBy => "filter-group-by",
            Self::SortBy => "filter-sort-by",
            Self::ThreadsPerProject => "filter-threads-per-project",
            Self::SubthreadsPerThread => "filter-subthreads-per-thread",
        }
    }

    /// The id of the open submenu, `filter-<name>-submenu`.
    const fn panel(self) -> &'static str {
        match self {
            Self::Projects => "filter-projects-submenu",
            Self::Owners => "filter-owners-submenu",
            Self::Subthreads => "filter-subthreads-submenu",
            Self::Tags => "filter-tags-submenu",
            Self::GroupBy => "filter-group-by-submenu",
            Self::SortBy => "filter-sort-by-submenu",
            Self::ThreadsPerProject => "filter-threads-per-project-submenu",
            Self::SubthreadsPerThread => "filter-subthreads-per-thread-submenu",
        }
    }
}

/// An entry of the filter menu, in the order it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterMenuItem {
    Heading(&'static str),
    Separator,
    /// A row that opens a submenu, with the choice in effect on its right, if it has one.
    Submenu {
        submenu: FilterSubmenu,
        label: &'static str,
        value: Option<String>,
    },
    /// A row that turns a choice on or off.
    Toggle {
        label: &'static str,
        checked: bool,
    },
}

impl Sidebar {
    /// Opens or closes the filter menu.
    pub fn toggle_filter_menu(&mut self, cx: &mut Context<Self>) {
        self.header_menu = (!self.filter_menu_open()).then_some(HeaderMenu::Filter(None));
        cx.notify();
    }

    /// Whether the filter menu is open.
    pub const fn filter_menu_open(&self) -> bool {
        matches!(self.header_menu, Some(HeaderMenu::Filter(_)))
    }

    /// The submenu open beside the filter menu.
    pub const fn filter_submenu(&self) -> Option<FilterSubmenu> {
        match self.header_menu {
            Some(HeaderMenu::Filter(submenu)) => submenu,
            _ => None,
        }
    }

    /// Opens the submenu of the filter menu, or closes the one open with `None`.
    pub fn open_filter_submenu(&mut self, submenu: Option<FilterSubmenu>, cx: &mut Context<Self>) {
        if self.filter_menu_open() && self.filter_submenu() != submenu {
            self.header_menu = Some(HeaderMenu::Filter(submenu));
            cx.notify();
        }
    }

    /// The entries of the filter menu, with the choices in effect, as print 25 of 28/11.
    pub fn filter_menu_items(&self) -> Vec<FilterMenuItem> {
        let list = &self.settings.list;
        let submenu = |submenu, label, value: Option<String>| FilterMenuItem::Submenu {
            submenu,
            label,
            value,
        };
        vec![
            FilterMenuItem::Heading("Filter by"),
            submenu(FilterSubmenu::Projects, "Projects", None),
            submenu(
                FilterSubmenu::Owners,
                "Owners",
                Some(list.owners.label().to_owned()),
            ),
            submenu(FilterSubmenu::Subthreads, "Subthreads", None),
            submenu(FilterSubmenu::Tags, "Tags", None),
            FilterMenuItem::Separator,
            submenu(
                FilterSubmenu::GroupBy,
                "Group by",
                Some(list.group_by.label().to_owned()),
            ),
            submenu(
                FilterSubmenu::SortBy,
                "Sort by",
                Some(list.sort_by.label().to_owned()),
            ),
            FilterMenuItem::Separator,
            FilterMenuItem::Heading("Display"),
            submenu(
                FilterSubmenu::ThreadsPerProject,
                "Threads Per Project",
                Some(limit_label(list.threads_per_project)),
            ),
            submenu(
                FilterSubmenu::SubthreadsPerThread,
                "Subthreads Per Thread",
                Some(limit_label(list.subthreads_per_thread)),
            ),
            FilterMenuItem::Toggle {
                label: "Show Tag Names",
                checked: list.show_tag_names,
            },
        ]
    }

    /// Groups the threads another way and keeps the choice.
    pub fn set_group_by(&mut self, group_by: GroupBy, cx: &mut Context<Self>) {
        self.settings.set_group_by(group_by);
        if self
            .selected
            .is_some_and(|thread| self.listed_thread(thread).is_none())
        {
            self.selected = None;
            self.kept_unread = None;
        }
        cx.notify();
    }

    /// Orders the threads another way and keeps the choice.
    pub fn set_sort_by(&mut self, sort_by: SortBy, cx: &mut Context<Self>) {
        self.settings.set_sort_by(sort_by);
        cx.notify();
    }

    /// Limits the top-level threads of each project, or shows them all, and keeps the choice.
    pub fn set_threads_per_project(&mut self, limit: Option<usize>, cx: &mut Context<Self>) {
        self.settings.set_threads_per_project(limit);
        cx.notify();
    }

    /// Shows the threads of anyone or only the person's, and keeps the choice.
    pub fn set_owners(&mut self, owners: Owners, cx: &mut Context<Self>) {
        self.settings.set_owners(owners);
        cx.notify();
    }

    /// Limits the direct children of each parent, or shows them all, and keeps the choice.
    pub fn set_subthreads_per_thread(&mut self, limit: Option<usize>, cx: &mut Context<Self>) {
        self.settings.set_subthreads_per_thread(limit);
        cx.notify();
    }

    /// Shows the names of each row's tags under its title, or their dots, and keeps the choice.
    pub fn toggle_show_tag_names(&mut self, cx: &mut Context<Self>) {
        let shown = !self.settings.list.show_tag_names;
        self.settings.set_show_tag_names(shown);
        cx.notify();
    }

    /// Shows or hides a kind of child thread, and keeps the choice.
    pub fn toggle_subthreads(&mut self, filter: SubthreadFilter, cx: &mut Context<Self>) {
        let shown = !self.settings.list.subthreads.get(filter);
        self.settings.set_subthread_shown(filter, shown);
        cx.notify();
    }

    pub(super) fn render_filter_button(
        &self,
        hover: Option<String>,
        window_height: Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = self.filter_menu_open();
        let visible = open || self.add_project_menu_open();
        div()
            .relative()
            .debug_selector(|| "thread-list-filter".to_owned())
            .child(
                IconButton::new("thread-list-filter", IconName::Filter)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Muted)
                    .toggle_state(open)
                    .when_some(hover.filter(|_| !visible), |this, hover| {
                        this.visible_on_hover(hover)
                    })
                    .tooltip(ui::Tooltip::text("Filter Threads"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_filter_menu(cx);
                    })),
            )
            .when(open, |button| {
                let trigger_bounds = Rc::new(Cell::new(Bounds::default()));
                button
                    .child(
                        canvas(
                            {
                                let trigger_bounds = trigger_bounds.clone();
                                move |area, _, _| trigger_bounds.set(area)
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .size_0()
                            .child(self.render_filter_menu(window_height, trigger_bounds, cx)),
                    )
            })
            .into_any_element()
    }

    /// The filter menu opens at the trigger and scrolls when it is taller than the window (L55).
    fn render_filter_menu(
        &self,
        window_height: Pixels,
        trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = self.filter_submenu();
        let header_height = px(crate::window::TITLE_BAR_HEIGHT + super::ROW_HEIGHT + 4.);
        let max_height = (window_height - header_height - px(FILTER_MENU_MARGIN)).max(px(0.));
        let submenu_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let menu = v_flex()
            .id("thread-list-filter-menu")
            .debug_selector(|| "thread-list-filter-menu".to_owned())
            .occlude()
            .p(px(MENU_PADDING))
            .w(px(FILTER_MENU_WIDTH))
            .max_h(max_height)
            .overflow_y_scroll()
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener({
                let submenu_bounds = submenu_bounds.clone();
                move |this, event: &gpui::MouseDownEvent, _, cx| {
                    if this.filter_menu_open()
                        && !trigger_bounds.get().contains(&event.position)
                        && !submenu_bounds.get().is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        this.header_menu = None;
                        cx.notify();
                    }
                }
            }))
            .children(self.filter_menu_items().into_iter().map(|item| {
                let panel = open
                    .filter(|active| matches!(&item, FilterMenuItem::Submenu { submenu, .. } if submenu == active))
                    .map(|submenu| self.render_submenu_panel(submenu, max_height, submenu_bounds.clone(), cx));
                Self::render_filter_item(item, panel, cx)
            }));
        // The local origin is the trigger's bottom-left corner.
        let header_row = px(super::ROW_HEIGHT);
        let trigger = Bounds::new(point(px(0.), -header_row), size(px(0.), header_row));
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Local)
                .attach(trigger, Anchor::BottomLeft)
                .offset(point(px(-8.), px(0.)))
                .snap_to_window_with_margin(px(FILTER_MENU_MARGIN))
                .child(menu),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn render_filter_item(
        item: FilterMenuItem,
        panel: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> AnyElement {
        match item {
            FilterMenuItem::Heading(text) => heading(text).into_any_element(),
            FilterMenuItem::Separator => separator().into_any_element(),
            FilterMenuItem::Submenu {
                submenu,
                label,
                value,
            } => submenu_row(submenu, label, value, panel.is_some())
                .relative()
                .children(panel)
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.open_filter_submenu(Some(submenu), cx);
                    }
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_filter_submenu(Some(submenu), cx);
                }))
                .into_any_element(),
            FilterMenuItem::Toggle { label, checked } => {
                option("filter-show-tag-names".to_owned(), label, checked)
                    .tooltip(ui::Tooltip::text(
                        "Show tag names for all threads in the sidebar.",
                    ))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.open_filter_submenu(None, cx);
                        }
                    }))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_show_tag_names(cx);
                    }))
                    .into_any_element()
            }
        }
    }

    fn render_submenu_panel(
        &self,
        submenu: FilterSubmenu,
        max_height: Pixels,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = submenu.panel();
        let panel = v_flex()
            .id(id)
            .debug_selector(move || id.to_owned())
            .relative()
            .occlude()
            .min_w(px(160.))
            .child(
                canvas(move |area, _, _| bounds.set(Some(area)), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                v_flex()
                    .id("filter-submenu-options")
                    .p(px(MENU_PADDING))
                    .max_h(max_height)
                    .overflow_y_scroll()
                    .rounded_md()
                    .bg(color(style::ELEMENT_BACKGROUND))
                    .border_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .child(self.render_submenu(submenu, cx)),
            );
        // Anchor to the scrolled row, with the panel's first choice level with it.
        let inset = px(MENU_PADDING + 1.);
        let target = Bounds::new(
            point(-inset, -inset),
            size(px(FILTER_MENU_WIDTH), px(ROW_HEIGHT)),
        );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_0()
            .child(
                deferred(
                    anchored()
                        .position_mode(AnchoredPositionMode::Local)
                        .attach(target, Anchor::TopRight)
                        .snap_to_window_with_margin(px(FILTER_MENU_MARGIN))
                        .child(panel),
                )
                .with_priority(2),
            )
            .into_any_element()
    }

    /// The choices of the submenu, each with a check on the one in effect.
    fn render_submenu(&self, submenu: FilterSubmenu, cx: &Context<Self>) -> AnyElement {
        let list = &self.settings.list;
        match submenu {
            FilterSubmenu::Projects => self.render_projects(cx).into_any_element(),
            FilterSubmenu::Owners => v_flex()
                .children(Owners::ALL.map(|owners| {
                    option(
                        format!("filter-owners-{}", setting_text(owners)),
                        owners.label(),
                        list.owners == owners,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.set_owners(owners, cx);
                        },
                    ))
                }))
                .into_any_element(),
            FilterSubmenu::Subthreads => v_flex()
                .children(SubthreadFilter::ALL.map(|filter| {
                    option(
                        format!("filter-subthreads-{}", setting_text(filter)),
                        filter.label(),
                        list.subthreads.get(filter),
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.toggle_subthreads(filter, cx);
                        },
                    ))
                }))
                .into_any_element(),
            FilterSubmenu::Tags => self.render_tags(cx).into_any_element(),
            FilterSubmenu::GroupBy => v_flex()
                .children(GroupBy::ALL.map(|group_by| {
                    option(
                        format!("filter-group-by-{}", setting_text(group_by)),
                        group_by.label(),
                        list.group_by == group_by,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.header_menu = None;
                            this.set_group_by(group_by, cx);
                        },
                    ))
                }))
                .into_any_element(),
            FilterSubmenu::SortBy => v_flex()
                .children(SortBy::ALL.map(|sort_by| {
                    option(
                        format!("filter-sort-by-{}", setting_text(sort_by)),
                        sort_by.label(),
                        list.sort_by == sort_by,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.set_sort_by(sort_by, cx);
                        },
                    ))
                }))
                .into_any_element(),
            FilterSubmenu::ThreadsPerProject => limit_options(
                "threads-per-project",
                list.threads_per_project,
                Self::set_threads_per_project,
                cx,
            )
            .into_any_element(),
            FilterSubmenu::SubthreadsPerThread => limit_options(
                "subthreads-per-thread",
                list.subthreads_per_thread,
                Self::set_subthreads_per_thread,
                cx,
            )
            .into_any_element(),
        }
    }

    /// The tags, each checked while it filters the threads, and "Manage Tags…", as the
    /// reference's `build_tag_filter_menu`.
    fn render_tags(&self, cx: &Context<Self>) -> impl IntoElement {
        let list = &self.settings.list;
        v_flex()
            .when(self.data.tags.is_empty(), |this| {
                this.child(muted("filter-no-tags", NO_TAGS))
            })
            .when(!self.data.tags.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("filter-tag-options")
                        .max_h(px(SUBMENU_LIST_HEIGHT))
                        .overflow_y_scroll()
                        .children(self.data.tags.iter().map(|tag| {
                            let id = tag.id;
                            option(
                                format!("filter-tag-{id}"),
                                tag.name.clone(),
                                list.tags.contains(&id),
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.settings.toggle_tag_filter(id);
                                    cx.notify();
                                },
                            ))
                        })),
                )
            })
            .child(separator())
            .child(manage_tags_entry("filter-manage-tags", cx))
    }

    /// The projects the sidebar shows (#160), as the reference's `build_visible_projects_menu`:
    /// "All Projects", checked when none was removed, which shows them all, and each project,
    /// checked while shown, which shows or removes it. Without projects it says so.
    fn render_projects(&self, cx: &Context<Self>) -> impl IntoElement {
        if self.data.projects.is_empty() {
            return v_flex().child(muted("filter-no-visible-projects", NO_VISIBLE_PROJECTS));
        }
        let hidden = &self.settings.list.hidden_projects;
        v_flex()
            .child(
                option(
                    "filter-all-projects".to_owned(),
                    "All Projects",
                    self.data
                        .projects
                        .iter()
                        .all(|project| !hidden.contains(&project.id)),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.show_all_projects(cx);
                })),
            )
            .child(
                v_flex()
                    .id("filter-project-options")
                    .max_h(px(SUBMENU_LIST_HEIGHT))
                    .overflow_y_scroll()
                    .children(self.data.projects.iter().map(|project| {
                        let id = project.id;
                        option(
                            format!("filter-project-{id}"),
                            self.project_label(id, project.name.clone()),
                            !hidden.contains(&id),
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.toggle_project_shown(id, cx);
                            },
                        ))
                    })),
            )
    }
}

const FILTER_MENU_MARGIN: f32 = 8.;
const FILTER_MENU_WIDTH: f32 = 216.;
const MENU_PADDING: f32 = 4.;
const ROW_HEIGHT: f32 = 24.;
const HEADING_HEIGHT: f32 = 22.;
const SEPARATOR_HEIGHT: f32 = 9.;
/// How tall a long list of a submenu grows before it scrolls.
const SUBMENU_LIST_HEIGHT: f32 = 168.;

/// The choices of a limit, "5" to "All", one per row (L55), each with the id
/// `filter-<name>-<choice>` and a check on the one in effect.
fn limit_options(
    name: &'static str,
    current: Option<usize>,
    choose: fn(&mut Sidebar, Option<usize>, &mut Context<Sidebar>),
    cx: &Context<Sidebar>,
) -> impl IntoElement {
    v_flex().children(THREAD_LIMITS.map(|limit| {
        let label = limit_label(limit);
        let id = format!("filter-{name}-{}", label.to_lowercase());
        option(id, label, current == limit).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                choose(this, limit, cx);
            },
        ))
    }))
}

fn heading(text: &'static str) -> impl IntoElement {
    div()
        .h(px(HEADING_HEIGHT))
        .flex_none()
        .px_2()
        .pt_1()
        .child(Label::new(text).size(LabelSize::XSmall).color(Color::Muted))
}

fn separator() -> impl IntoElement {
    div()
        .h(px(SEPARATOR_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .child(div().w_full().h(px(1.)).bg(color(style::BORDER_VARIANT)))
}

fn muted(id: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .debug_selector(move || id.to_owned())
        .h(px(ROW_HEIGHT))
        .px_2()
        .flex()
        .items_center()
        .child(
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Disabled),
        )
}

/// A row that opens a submenu: its label, the choice in effect in gray and the ›.
fn submenu_row(
    submenu: FilterSubmenu,
    label: &'static str,
    value: Option<String>,
    open: bool,
) -> Stateful<Div> {
    let id = submenu.selector();
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .h(px(ROW_HEIGHT))
        .flex_none()
        .px_2()
        .gap_2()
        .justify_between()
        .rounded_sm()
        .cursor_pointer()
        .when(open, |row| row.bg(color(style::ROW_HOVER)))
        .hover(|row| row.bg(color(style::ROW_HOVER)))
        .child(Label::new(label).size(LabelSize::Small))
        .child(
            h_flex()
                .gap_1()
                .when_some(value, |this, value| {
                    this.child(Label::new(value).size(LabelSize::Small).color(Color::Muted))
                })
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                ),
        )
}

/// A choice of the menu, with a check on the one in effect.
fn option(id: String, label: impl Into<SharedString>, checked: bool) -> Stateful<Div> {
    let selector = if checked {
        format!("{id}-checked")
    } else {
        id.clone()
    };
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .h(px(ROW_HEIGHT))
        .flex_none()
        .px_2()
        .gap_2()
        .justify_between()
        .rounded_sm()
        .cursor_pointer()
        .hover(|row| row.bg(color(style::ROW_HOVER)))
        .child(Label::new(label).size(LabelSize::Small))
        .when(checked, |row| {
            row.child(
                Icon::new(IconName::Check)
                    .size(IconSize::XSmall)
                    .color(Color::Accent),
            )
        })
}
