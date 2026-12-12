//! The review bar and its menus.

use gpui::{Entity, WeakEntity};
use trama_core::CheckoutId;
use trama_runtime::DiffBase;
use ui::{ButtonLike, ContextMenu, PopoverMenu, Tooltip, prelude::*};

use crate::changes_panel::diff_stat;
use crate::style::{self, color};
use crate::thread_changes::ThreadChanges;
use crate::{ToggleDiffFileFolds, ToggleDiffFilesSeen};

use super::{
    ALL_PROJECTS, BRANCH, Branches, CHANGE_COMPARISON_BASE, CHANGE_COMPARISON_BRANCH,
    COLLAPSE_ALL_FILES, COULD_NOT_LOAD_BRANCHES, DISPLAY_OPTIONS, DiffTab, EXPAND_ALL_FILES,
    FILTER_BY_PROJECT, HIDE_COMMENTS, LAST_COMMIT, LAST_TURN, LOOKING_FOR_BRANCHES,
    MARK_ALL_AS_SEEN, MARK_ALL_AS_UNSEEN, SHOW_COMMENTS, SINCE, UNAVAILABLE_PROJECT, YOUR_CHECKOUT,
    seen_progress_text, seen_progress_tooltip,
};

impl DiffTab {
    /// Reads the local branches of the first project, for the picker.
    fn load_branches(
        &mut self,
        checkout: CheckoutId,
        menu: WeakEntity<ContextMenu>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let changes = self.changes.read(cx);
        let (runtime, thread) = (changes.host().runtime().clone(), changes.thread());
        let read = changes
            .host()
            .spawn(async move { runtime.local_branches(thread, checkout).await });
        self.loading_branches = Some(cx.spawn_in(window, async move |this, cx| {
            let found = match read.await {
                Ok(Ok(branches)) => Branches::Found(branches),
                Ok(Err(error)) => Branches::Failed(error.to_string()),
                Err(error) => Branches::Failed(error.to_string()),
            };
            this.update_in(cx, |this, _, cx| {
                this.branches = found;
                this.loading_branches = None;
                cx.notify();
            })
            .ok();
            menu.update_in(cx, ContextMenu::rebuild).ok();
        }));
    }

    pub(super) fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let changes = self.changes.read(cx);
        let base = changes.base().clone();
        let tab = cx.entity().downgrade();
        h_flex()
            .debug_selector(|| "diff-bar".to_owned())
            .h(px(30.))
            .flex_none()
            .px_2()
            .gap_1()
            .justify_between()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(base_selector(&base, changes.branch_label(), tab.clone()))
                    .when(matches!(base, DiffBase::Branch { .. }), |this| {
                        this.child(Self::branch_picker(&base, cx))
                    })
                    .when(changes.has_projects(), |this| {
                        this.child(project_filter(changes, tab))
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_none()
                    .when(!self.files.is_empty(), |this| {
                        let (seen, total) = changes.seen_progress();
                        let tooltip = seen_progress_tooltip(seen, total);
                        this.child(
                            div()
                                .id("diff-seen-progress")
                                .debug_selector(|| "diff-seen-progress".to_owned())
                                .tooltip(Tooltip::text(tooltip))
                                .child(
                                    Label::new(seen_progress_text(seen, total))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                        )
                    })
                    .child(diff_stat(self.counts(), "pane-diff-stat".to_owned()))
                    .child(Self::display_options(cx)),
            )
    }

    /// "…", as the reference's `diff-display-options`.
    fn display_options(cx: &Context<Self>) -> impl IntoElement {
        let tab = cx.entity().downgrade();
        div()
            .debug_selector(|| "diff-display-options".to_owned())
            .child(
                PopoverMenu::new("diff-display-options")
                    .anchor(gpui::Anchor::TopRight)
                    .attach(gpui::Anchor::BottomRight)
                    .menu(move |window, cx| Some(display_options_menu(tab.clone(), window, cx)))
                    .trigger_with_tooltip(
                        IconButton::new("diff-display-options", IconName::Ellipsis)
                            .icon_size(IconSize::Small),
                        Tooltip::text(DISPLAY_OPTIONS),
                    ),
            )
    }

    fn branch_picker(_: &DiffBase, cx: &Context<Self>) -> impl IntoElement {
        let tab = cx.entity().downgrade();
        div()
            .debug_selector(|| "branch-base-picker".to_owned())
            .child(
                PopoverMenu::new("branch-base-picker")
                    .menu(move |window, cx| {
                        let tab = tab.upgrade()?;
                        branch_menu(&tab, window, cx)
                    })
                    .trigger_with_tooltip(
                        ButtonLike::new("branch-base-picker-trigger").child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Icon::new(IconName::GitBranch)
                                        .size(IconSize::XSmall)
                                        .color(Color::Muted),
                                )
                                .child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(IconSize::XSmall)
                                        .color(Color::Muted),
                                ),
                        ),
                        Tooltip::text(CHANGE_COMPARISON_BRANCH),
                    ),
            )
    }
}

/// The base selector, as the reference's `diff-base-selector-trigger`.
fn base_selector(
    base: &DiffBase,
    branch: Option<String>,
    tab: WeakEntity<DiffTab>,
) -> impl IntoElement {
    let label = match base {
        DiffBase::Branch { .. } => format!("{SINCE} {}", branch.as_deref().unwrap_or(BRANCH)),
        DiffBase::LastCommit => format!("{SINCE} {LAST_COMMIT}"),
        DiffBase::LastTurn => format!("{SINCE} {LAST_TURN}"),
    };
    div()
        .debug_selector(|| "diff-base-selector-trigger".to_owned())
        .child(
            PopoverMenu::new("diff-base-selector")
                .menu(move |window, cx| Some(base_menu(tab.clone(), window, cx)))
                .trigger_with_tooltip(
                    ButtonLike::new("diff-base-selector-trigger").child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .debug_selector({
                                        let label = label.clone();
                                        move || format!("diff-base-label-{label}")
                                    })
                                    .child(Label::new(label).size(LabelSize::Small)),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            ),
                    ),
                    Tooltip::text(CHANGE_COMPARISON_BASE),
                ),
        )
}

/// The bases in the order of the selector's menu, as the reference's.
type BaseEntry = (&'static str, fn() -> DiffBase);

const BASES: [BaseEntry; 3] = [
    (BRANCH, DiffBase::default_branch),
    (LAST_COMMIT, || DiffBase::LastCommit),
    (LAST_TURN, || DiffBase::LastTurn),
];

/// The place of the base in [`BASES`].
const fn base_index(base: &DiffBase) -> usize {
    match base {
        DiffBase::Branch { .. } => 0,
        DiffBase::LastCommit => 1,
        DiffBase::LastTurn => 2,
    }
}

/// "Cycle Diff Base", as the reference's: Last Commit, then Branch, then Last Turn, then Last
/// Commit again (another order than the menu's).
pub const fn next_base(base: &DiffBase) -> DiffBase {
    match base {
        DiffBase::LastCommit => DiffBase::default_branch(),
        DiffBase::Branch { .. } => DiffBase::LastTurn,
        DiffBase::LastTurn => DiffBase::LastCommit,
    }
}

/// The base selector's menu: "Branch", "Last Commit" and "Last Turn", the current one checked.
pub fn base_menu(
    tab: WeakEntity<DiffTab>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let current = tab
        .upgrade()
        .map_or(0, |tab| base_index(tab.read(cx).changes.read(cx).base()));
    ContextMenu::build(window, cx, move |menu, _, _| {
        BASES
            .iter()
            .enumerate()
            .fold(menu, |menu, (index, (label, base))| {
                let tab = tab.clone();
                let base = *base;
                menu.toggleable_entry(
                    *label,
                    index == current,
                    ui::IconPosition::End,
                    None,
                    move |_, cx| {
                        tab.update(cx, |tab, cx| tab.set_base(base(), cx)).ok();
                    },
                )
            })
    })
}

/// The branch picker's menu: the default branch, then the local branches.
fn branch_menu(
    tab: &Entity<DiffTab>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<ContextMenu>> {
    let checkout = tab.read(cx).changes.read(cx).projects().first()?.checkout;
    tab.update(cx, |tab, _| tab.branches = Branches::Looking);
    let weak = tab.downgrade();
    let menu = ContextMenu::build_persistent(window, cx, move |menu, _, cx| {
        let menu = menu.keep_open_on_confirm(false).header(YOUR_CHECKOUT);
        let Some(tab) = weak.upgrade() else {
            return menu;
        };
        let tab = tab.read(cx);
        let base = tab.changes.read(cx).base();
        let choose = |branch: String| {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |tab, cx| {
                    let base = tab
                        .changes
                        .read(cx)
                        .base()
                        .with_branch(checkout, branch.clone());
                    tab.set_base(base, cx);
                })
                .ok();
            }
        };
        match &tab.branches {
            Branches::Looking => menu.label(LOOKING_FOR_BRANCHES),
            Branches::Failed(error) => menu.label(format!("{COULD_NOT_LOAD_BRANCHES}{error}")),
            Branches::Found(found) => found.iter().fold(menu, |menu, name| {
                let on = base.branch_for(checkout) == Some(name.as_str());
                menu.toggleable_entry(
                    name.clone(),
                    on,
                    ui::IconPosition::End,
                    None,
                    choose(name.clone()),
                )
            }),
        }
    });
    tab.update(cx, |tab, cx| {
        tab.branch_popover = Some(menu.downgrade());
        tab.load_branches(checkout, menu.downgrade(), window, cx);
    });
    Some(menu)
}

/// The diff's "…" (Display Options): the labels say what the entry will do, as the reference's.
pub fn display_options_menu(
    tab: WeakEntity<DiffTab>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let (has_files, all_folded, all_seen, comments_shown) =
        tab.upgrade().map_or((false, false, false, true), |tab| {
            let tab = tab.read(cx);
            (
                !tab.files.is_empty(),
                tab.all_folded(),
                tab.all_seen(cx),
                tab.comments_shown(),
            )
        });
    ContextMenu::build(window, cx, move |menu, _, _| {
        let (folds, seen, comments) = (tab.clone(), tab.clone(), tab);
        // The file entries show only while the diff has files, as the reference's.
        let menu = if has_files {
            menu.entry(
                if all_folded {
                    EXPAND_ALL_FILES
                } else {
                    COLLAPSE_ALL_FILES
                },
                Some(Box::new(ToggleDiffFileFolds)),
                move |_, cx| {
                    folds.update(cx, DiffTab::toggle_all_folds).ok();
                },
            )
            .entry(
                if all_seen {
                    MARK_ALL_AS_UNSEEN
                } else {
                    MARK_ALL_AS_SEEN
                },
                Some(Box::new(ToggleDiffFilesSeen)),
                move |_, cx| {
                    seen.update(cx, DiffTab::toggle_all_seen).ok();
                },
            )
            .separator()
        } else {
            menu
        };
        menu.entry(
            if comments_shown {
                HIDE_COMMENTS
            } else {
                SHOW_COMMENTS
            },
            None,
            move |_, cx| {
                comments.update(cx, DiffTab::toggle_comments).ok();
            },
        )
    })
}

/// The project filter, as the reference's `diff-worktree-selector-trigger`.
fn project_filter(changes: &ThreadChanges, tab: WeakEntity<DiffTab>) -> impl IntoElement {
    // A filter on a project the thread no longer has, or whose folder is gone, shows as the
    // reference's "Unavailable Project".
    let label: SharedString = match changes.filter() {
        None => ALL_PROJECTS.into(),
        Some(only) => changes
            .diff()
            .and_then(|diff| {
                diff.projects
                    .iter()
                    .find(|project| project.checkout == only)
            })
            .filter(|project| project.root.is_dir())
            .map_or_else(
                || UNAVAILABLE_PROJECT.into(),
                |project| project.name.clone().into(),
            ),
    };
    div()
        .debug_selector(|| "diff-worktree-selector-trigger".to_owned())
        .child(
            PopoverMenu::new("diff-worktree-selector")
                .menu(move |window, cx| {
                    let changes = tab.upgrade()?.read(cx).changes.clone();
                    Some(project_menu(&changes, window, cx))
                })
                .trigger_with_tooltip(
                    ButtonLike::new("diff-worktree-selector-trigger").child(
                        h_flex()
                            .gap_1()
                            .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            ),
                    ),
                    Tooltip::text(FILTER_BY_PROJECT),
                ),
        )
}

/// The project filter's menu: "All Projects", then each project, the current one checked.
pub fn project_menu(
    changes: &Entity<ThreadChanges>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let (projects, filter) = {
        let read = changes.read(cx);
        let projects: Vec<(CheckoutId, String)> = read
            .diff()
            .map(|diff| {
                diff.projects
                    .iter()
                    .map(|project| (project.checkout, project.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        (projects, read.filter())
    };
    let changes = changes.clone();
    ContextMenu::build(window, cx, move |menu, _, _| {
        let choose = |only: Option<CheckoutId>| {
            let changes = changes.clone();
            move |_: &mut Window, cx: &mut App| {
                changes.update(cx, |changes, cx| changes.set_filter(only, cx));
            }
        };
        let menu = menu.toggleable_entry(
            ALL_PROJECTS,
            filter.is_none(),
            ui::IconPosition::End,
            None,
            choose(None),
        );
        projects.into_iter().fold(menu, |menu, (checkout, name)| {
            menu.toggleable_entry(
                name,
                filter == Some(checkout),
                ui::IconPosition::End,
                None,
                choose(Some(checkout)),
            )
        })
    })
}
