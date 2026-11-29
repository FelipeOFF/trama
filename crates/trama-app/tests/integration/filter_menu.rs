//! The sidebar's "Filter Threads" menu (#172) in the GPUI test context, as print 25 of 28/11 and
//! `m6-reference-shell.md` (`thread-list-filter`): "Filter by" with Projects, Owners, Subthreads
//! and Tags, then Group by and Sort by, then "Display" with the two limits and "Show Tag Names".
//! Each row but the last opens a submenu and shows the choice in effect on its right.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::sidebar::{FilterMenuItem, FilterSubmenu, NO_VISIBLE_PROJECTS};
use trama_app::sidebar_settings::SidebarSettings;
use trama_app::thread_list::{Owners, SortBy};

use crate::common::{Env, answer, bounds, shows, until};

fn items(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<FilterMenuItem> {
    window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).filter_menu_items()
    })
}

fn submenu(label: &'static str, submenu: FilterSubmenu, value: Option<&str>) -> FilterMenuItem {
    FilterMenuItem::Submenu {
        submenu,
        label,
        value: value.map(str::to_owned),
    }
}

fn open_filter_menu(cx: &mut VisualTestContext) {
    until(cx, |cx| shows(cx, "section-projects".to_owned()));
    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    click(cx, "thread-list-filter");
    until(cx, |cx| shows(cx, "thread-list-filter-menu".to_owned()));
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_menu_has_the_rows_of_the_reference_with_the_choices_in_effect(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.answered("Project thread");
    std::fs::write(
        env.settings_file(),
        r#"{ "thread_list": { "owners": "me", "sort_by": "creation", "threads_per_project": 25, "subthreads_per_thread": 10 } }"#,
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    assert_eq!(
        items(&window, cx),
        [
            FilterMenuItem::Heading("Filter by"),
            submenu("Projects", FilterSubmenu::Projects, None),
            submenu("Owners", FilterSubmenu::Owners, Some("Me")),
            submenu("Subthreads", FilterSubmenu::Subthreads, None),
            submenu("Tags", FilterSubmenu::Tags, None),
            FilterMenuItem::Separator,
            submenu("Group by", FilterSubmenu::GroupBy, Some("Project")),
            submenu("Sort by", FilterSubmenu::SortBy, Some("Creation Time")),
            FilterMenuItem::Separator,
            FilterMenuItem::Heading("Display"),
            submenu(
                "Threads Per Project",
                FilterSubmenu::ThreadsPerProject,
                Some("25")
            ),
            submenu(
                "Subthreads Per Thread",
                FilterSubmenu::SubthreadsPerThread,
                Some("10")
            ),
            FilterMenuItem::Toggle {
                label: "Show Tag Names",
                checked: false,
            },
        ]
    );

    open_filter_menu(cx);
    let rows = [
        "filter-projects",
        "filter-owners",
        "filter-subthreads",
        "filter-tags",
        "filter-group-by",
        "filter-sort-by",
        "filter-threads-per-project",
        "filter-subthreads-per-thread",
        "filter-show-tag-names",
    ];
    let tops: Vec<_> = rows
        .iter()
        .map(|row| bounds(cx, (*row).to_owned()).origin.y)
        .collect();
    assert!(
        tops.is_sorted(),
        "the rows in the order of the print: {tops:?}"
    );
    // The choices are in their submenus, not in the menu.
    assert!(!shows(cx, "filter-owners-anyone".to_owned()));
    assert!(!shows(cx, "filter-group-by-time".to_owned()));
}

#[gpui::test]
fn a_submenu_opens_beside_its_row_and_keeps_the_choice(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.answered("Project thread");
    let (window, cx) = env.open(cx);
    open_filter_menu(cx);

    click(cx, "filter-owners");
    until(cx, |cx| shows(cx, "filter-owners-submenu".to_owned()));
    let menu = bounds(cx, "thread-list-filter-menu".to_owned());
    let row = bounds(cx, "filter-owners".to_owned());
    let options = bounds(cx, "filter-owners-submenu".to_owned());
    assert!(
        options.left() >= menu.right() - gpui::px(1.),
        "the submenu opens to the right: {options:?} {menu:?}"
    );
    let first = bounds(cx, "filter-owners-anyone-checked".to_owned());
    assert!(
        (first.top() - row.top()).abs() <= gpui::px(2.),
        "its first choice lines up with the row: {first:?} {row:?}"
    );

    click(cx, "filter-owners-me");
    until(cx, |cx| shows(cx, "filter-owners-me-checked".to_owned()));
    assert_eq!(
        SidebarSettings::load(env.settings_file()).list.owners,
        Owners::Me
    );
    assert!(items(&window, cx).contains(&submenu("Owners", FilterSubmenu::Owners, Some("Me"))));

    // Hovering another row opens its submenu in place of the first.
    let sort = bounds(cx, "filter-sort-by".to_owned()).center();
    cx.simulate_mouse_move(sort, None, Modifiers::none());
    until(cx, |cx| shows(cx, "filter-sort-by-submenu".to_owned()));
    assert!(!shows(cx, "filter-owners-submenu".to_owned()));
    click(cx, "filter-sort-by-last_response");
    until(cx, |_| {
        SidebarSettings::load(env.settings_file()).list.sort_by == SortBy::LastResponse
    });
    assert!(shows(cx, "thread-list-filter-menu".to_owned()));

    // Closing the menu closes the submenu, and it opens again without it.
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, trama_app::Sidebar::toggle_filter_menu);
    });
    until(cx, |cx| !shows(cx, "thread-list-filter-menu".to_owned()));
    open_filter_menu(cx);
    assert!(!shows(cx, "filter-sort-by-submenu".to_owned()));
}

#[gpui::test]
fn the_projects_submenu_without_projects_says_so(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.without_project();
    let (_window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, "section-threads".to_owned()));
    let header = bounds(cx, "section-threads".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    click(cx, "thread-list-filter");

    click(cx, "filter-projects");
    until(cx, |cx| shows(cx, "filter-no-visible-projects".to_owned()));
    assert!(!shows(cx, "filter-all-projects".to_owned()));
    assert_eq!(NO_VISIBLE_PROJECTS, "No Visible Projects");
}
