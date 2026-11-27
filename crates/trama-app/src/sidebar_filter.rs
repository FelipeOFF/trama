//! The filter menu of the sidebar (#144, L20): the reference's `thread-list-filter`, "Filter
//! Threads", on the header of the first section. It keeps each choice in `thread_list.*`.
//!
//! The reference has "Filter by" (the tags, with "Manage Tags…"), "Owners", "Subthreads" (the kinds of child thread
//! shown), "Threads Per Project", "Subthreads Per Thread" and "Display" ("Show Tag Names") in this
//! menu, and "Group By" and
//! "Sort By" in the Sidebar page of its settings window. Trama has no settings window yet, so the
//! two come first here (L51).

use gpui::{ClickEvent, Stateful, anchored, deferred};
use ui::prelude::*;

use super::tags::{NO_TAGS, manage_tags_entry};
use super::{HeaderMenu, Sidebar};
use crate::style::{self, color};
use crate::thread_list::{GroupBy, Owners, SortBy, SubthreadFilter, THREAD_LIMITS, limit_label};

impl Sidebar {
    /// Opens or closes the filter menu.
    pub fn toggle_filter_menu(&mut self, cx: &mut Context<Self>) {
        self.header_menu = (!self.filter_menu_open()).then_some(HeaderMenu::Filter);
        cx.notify();
    }

    /// Whether the filter menu is open.
    pub fn filter_menu_open(&self) -> bool {
        self.header_menu == Some(HeaderMenu::Filter)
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
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = self.filter_menu_open();
        div()
            .debug_selector(|| "thread-list-filter".to_owned())
            .child(
                IconButton::new("thread-list-filter", IconName::Filter)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Muted)
                    .toggle_state(open)
                    .when_some(hover.filter(|_| !open), |this, hover| {
                        this.visible_on_hover(hover)
                    })
                    .tooltip(ui::Tooltip::text("Filter Threads"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        // Outside dismissal can run earlier during the same mouse-up.
                        this.header_menu = (!open).then_some(HeaderMenu::Filter);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// The open filter menu, below the top of the sidebar.
    pub(super) fn render_filter_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.filter_menu_open() {
            return None;
        }
        let menu = v_flex()
            .id("thread-list-filter-menu")
            .debug_selector(|| "thread-list-filter-menu".to_owned())
            .occlude()
            .p_1()
            .min_w(px(200.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.filter_menu_open() {
                    this.header_menu = None;
                }
                cx.notify();
            }))
            .child(self.render_organization(cx))
            .child(separator())
            .child(self.render_visibility(cx));
        Some(
            deferred(
                anchored()
                    .position(gpui::point(px(self.settings.width - 8.), px(28.)))
                    .anchor(gpui::Anchor::TopRight)
                    .child(menu),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// "Group By" and "Sort By", which the reference has in its settings window (L51).
    fn render_organization(&self, cx: &Context<Self>) -> impl IntoElement {
        let list = &self.settings.list;
        v_flex()
            .child(heading("Group By"))
            .children(GroupBy::ALL.map(|group_by| {
                option(
                    format!("filter-group-by-{}", group_by.as_str()),
                    group_by.label(),
                    list.group_by == group_by,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.header_menu = None;
                    this.set_group_by(group_by, cx);
                }))
            }))
            .child(separator())
            .child(heading("Sort By"))
            .children(SortBy::ALL.map(|sort_by| {
                option(
                    format!("filter-sort-by-{}", sort_by.as_str()),
                    sort_by.label(),
                    list.sort_by == sort_by,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_sort_by(sort_by, cx);
                }))
            }))
    }

    /// What the threads shown are: the tags, the owners, the kinds of child thread and the
    /// limits, as the reference's menu.
    fn render_visibility(&self, cx: &Context<Self>) -> impl IntoElement {
        let list = &self.settings.list;
        v_flex()
            .child(heading("Filter by"))
            .when(self.data.tags.is_empty(), |this| {
                this.child(
                    div()
                        .debug_selector(|| "filter-no-tags".to_owned())
                        .px_2()
                        .py_0p5()
                        .child(
                            Label::new(NO_TAGS)
                                .size(LabelSize::Small)
                                .color(Color::Disabled),
                        ),
                )
            })
            .when(!self.data.tags.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("filter-tag-options")
                        .max_h(px(96.))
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
            .child(manage_tags_entry("filter-manage-tags", cx))
            .child(separator())
            .child(heading("Owners"))
            .children(Owners::ALL.map(|owners| {
                option(
                    format!("filter-owners-{}", owners.as_str()),
                    owners.label(),
                    list.owners == owners,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_owners(owners, cx);
                }))
            }))
            .child(separator())
            .child(heading("Subthreads"))
            .children(SubthreadFilter::ALL.map(|filter| {
                option(
                    format!("filter-subthreads-{}", filter.key()),
                    filter.label(),
                    list.subthreads.get(filter),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_subthreads(filter, cx);
                }))
            }))
            .child(separator())
            .child(heading("Threads Per Project"))
            .child(limit_options(
                "threads-per-project",
                list.threads_per_project,
                Self::set_threads_per_project,
                cx,
            ))
            .child(separator())
            .child(heading("Subthreads Per Thread"))
            .child(limit_options(
                "subthreads-per-thread",
                list.subthreads_per_thread,
                Self::set_subthreads_per_thread,
                cx,
            ))
            .child(separator())
            .child(heading("Display"))
            .child(
                option(
                    "filter-show-tag-names".to_owned(),
                    "Show Tag Names",
                    list.show_tag_names,
                )
                .tooltip(ui::Tooltip::text(
                    "Show tag names for all threads in the sidebar.",
                ))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_show_tag_names(cx);
                })),
            )
    }
}

/// The choices of a limit, "5" to "All", side by side so the menu fits the window, each with the
/// id `filter-<name>-<choice>`; the one in effect is highlighted.
fn limit_options(
    name: &'static str,
    current: Option<usize>,
    choose: fn(&mut Sidebar, Option<usize>, &mut Context<Sidebar>),
    cx: &Context<Sidebar>,
) -> impl IntoElement {
    h_flex()
        .px_1()
        .py_0p5()
        .gap_0p5()
        .children(THREAD_LIMITS.map(|limit| {
            let label = limit_label(limit);
            let id = format!("filter-{name}-{}", label.to_lowercase());
            let checked = current == limit;
            let selector = if checked {
                format!("{id}-checked")
            } else {
                id.clone()
            };
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector)
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .when(checked, |chip| chip.bg(color(style::ROW_SELECTED)))
                .hover(|chip| chip.bg(color(style::ROW_HOVER)))
                .child(Label::new(label).size(LabelSize::Small).color(if checked {
                    Color::Accent
                } else {
                    Color::Default
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    choose(this, limit, cx);
                }))
        }))
}

fn heading(text: &'static str) -> impl IntoElement {
    div()
        .px_2()
        .pt_1()
        .child(Label::new(text).size(LabelSize::XSmall).color(Color::Muted))
}

fn separator() -> impl IntoElement {
    div().my_1().h(px(1.)).bg(color(style::BORDER_VARIANT))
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
        .px_2()
        .py_0p5()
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
