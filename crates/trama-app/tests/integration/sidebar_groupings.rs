//! The sidebar's groupings, sections, limit and manual order (#144, L20) in the GPUI test
//! context, with the runtime inside the app: the reference's section titles, "Pinned", "Unread"
//! and "Bookmarks", "Show more", and a drag that reorders the threads and stays.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use trama_app::TramaWindow;
use trama_app::sidebar::{REREAD_INTERVAL, Row};
use trama_app::sidebar_data::{Marks, Project, SidebarData, ThreadRow, Times};
use trama_app::sidebar_settings::SidebarSettings;
use trama_app::thread_list::{self, GroupBy, Owners, SortBy, ThreadListSettings, TimeBucket};
use trama_core::{FixedClock, ThreadId, ThreadStatus, Timestamp, WorkspaceId};

use crate::common::{Env, answer, bounds, shows, until};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn row(thread: ThreadId) -> String {
    format!("thread-{thread}")
}

/// The titles of the sections the sidebar shows, in order.
fn section_labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<String> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Section { label, .. } => Some(label),
                _ => None,
            })
            .collect()
    })
}

/// The threads of the section with the title, in the order the sidebar shows them.
fn threads_under(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
    title: &str,
) -> Vec<ThreadId> {
    window.read_with(cx, |window, cx| {
        let mut inside = false;
        let mut threads = Vec::new();
        for row in window.sidebar().read(cx).rows() {
            match row {
                Row::Section { label, .. } => inside = label == title,
                Row::Thread { row, .. } | Row::Bookmark(row) if inside => threads.push(row.id),
                _ => {}
            }
        }
        threads
    })
}

/// Opens the filter menu from the header of the first section, shown on hover.
fn open_filter_menu(cx: &mut VisualTestContext, header: &str) {
    let header = bounds(cx, format!("section-{header}")).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    let button = bounds(cx, "thread-list-filter".to_owned()).center();
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "thread-list-filter-menu".to_owned()));
}

fn choose(cx: &mut VisualTestContext, option: &str) {
    let at = bounds(cx, option.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn drag(cx: &mut VisualTestContext, thread: ThreadId, target: ThreadId) {
    let from = bounds(cx, row(thread)).center();
    let to = bounds(cx, row(target)).center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(0.), px(-4.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}

#[test]
fn the_time_buckets_follow_the_persons_days_weeks_and_months() {
    // Wednesday, 25 November 2026, at noon in UTC.
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();
    let at = |text: &str| {
        let zoned: jiff::Zoned = text.parse().unwrap();
        Timestamp::from_millis(zoned.timestamp().as_millisecond())
    };
    let bucket = |text: &str| TimeBucket::for_timestamp(at(text), &now);

    assert_eq!(bucket("2026-11-25T00:01:00+00:00[UTC]"), TimeBucket::Today);
    assert_eq!(
        bucket("2026-11-24T23:59:00+00:00[UTC]"),
        TimeBucket::Yesterday
    );
    // Monday of the same ISO week.
    assert_eq!(
        bucket("2026-11-23T08:00:00+00:00[UTC]"),
        TimeBucket::ThisWeek
    );
    // Sunday of the week before.
    let november = bucket("2026-11-22T08:00:00+00:00[UTC]");
    assert_eq!(november.label(&now), "November");
    assert_eq!(november.group(), "month-2026-11");
    let december = bucket("2025-12-31T08:00:00+00:00[UTC]");
    assert_eq!(december.label(&now), "December 2025");
    // The same instant, in a zone where it is already the next day.
    let tokyo: jiff::Zoned = "2026-11-25T12:00:00+09:00[Asia/Tokyo]".parse().unwrap();
    assert_eq!(
        TimeBucket::for_timestamp(at("2026-11-24T16:00:00+00:00[UTC]"), &tokyo),
        TimeBucket::Today
    );

    let mut order = vec![
        TimeBucket::Unknown,
        december,
        TimeBucket::Today,
        november,
        TimeBucket::ThisWeek,
        TimeBucket::Yesterday,
    ];
    order.sort();
    assert_eq!(
        order,
        [
            TimeBucket::Today,
            TimeBucket::Yesterday,
            TimeBucket::ThisWeek,
            november,
            december,
            TimeBucket::Unknown,
        ]
    );
    assert_eq!(TimeBucket::Unknown.label(&now), "Unknown date");
}

#[gpui::test]
fn each_grouping_shows_the_sections_of_the_reference(cx: &mut TestAppContext) {
    let tuesday: jiff::Zoned = "2026-11-24T12:00:00+00:00[UTC]".parse().unwrap();
    let clock = Arc::new(FixedClock::at(Timestamp::from_millis(
        tuesday.timestamp().as_millisecond(),
    )));
    let env = Env::with(|options| {
        options
            .with_clock(Arc::clone(&clock))
            .with_time_zone(tuesday.time_zone().clone())
    });
    let yesterday = env.without_project();
    let archived = env.without_project();
    clock.advance(DAY);
    let today = env.without_project();
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.archive_thread(archived).await }),
        )
        .unwrap()
        .unwrap();
    let (window, cx) = env.open(cx);
    assert_eq!(section_labels(&window, cx), ["Threads"]);

    open_filter_menu(cx, "threads");
    choose(cx, "filter-tags");
    assert!(shows(cx, "filter-no-tags".to_owned()));
    choose(cx, "filter-group-by");
    assert!(shows(cx, "filter-group-by-project-checked".to_owned()));
    choose(cx, "filter-group-by-time");
    until(cx, |cx| shows(cx, "section-today".to_owned()));
    assert_eq!(section_labels(&window, cx), ["Today", "Yesterday"]);
    assert_eq!(threads_under(&window, cx, "Today"), [today]);
    assert_eq!(threads_under(&window, cx, "Yesterday"), [yesterday]);
    assert_eq!(
        SidebarSettings::load(env.settings_file()).list.group_by,
        GroupBy::Time
    );
    assert!(!shows(cx, "thread-list-filter-menu".to_owned()));

    clock.advance(DAY);
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        shows(cx, "section-this_week".to_owned())
    });
    assert_eq!(section_labels(&window, cx), ["Yesterday", "This Week"]);
    assert_eq!(threads_under(&window, cx, "Yesterday"), [today]);
    assert_eq!(threads_under(&window, cx, "This Week"), [yesterday]);
    let header = bounds(cx, "section-yesterday".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    choose(cx, "sidebar-new-thread-threads");
    until(cx, |cx| shows(cx, "new-thread-no-project".to_owned()));

    let set = |cx: &mut VisualTestContext, group_by| {
        window.update(cx, |window, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| sidebar.set_group_by(group_by, cx));
        });
        cx.run_until_parked();
    };
    set(cx, GroupBy::State);
    assert_eq!(section_labels(&window, cx), ["Active", "Archive"]);
    assert_eq!(threads_under(&window, cx, "Active"), [today, yesterday]);
    assert_eq!(threads_under(&window, cx, "Archive"), [archived]);
    choose(cx, &row(archived));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).store().read(cx).thread() == archived)
        })
    });
    let archived_row = bounds(cx, row(archived)).center();
    cx.simulate_mouse_down(archived_row, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(archived_row, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "thread-menu-view-details".to_owned()));
    set(cx, GroupBy::Owner);
    assert_eq!(section_labels(&window, cx), ["You"]);
    assert_eq!(threads_under(&window, cx, "You"), [today, yesterday]);
    set(cx, GroupBy::Tag);
    assert_eq!(section_labels(&window, cx), ["Untagged"]);
    set(cx, GroupBy::Project);
    assert_eq!(section_labels(&window, cx), ["Threads"]);

    // Every thread is the local person's until the server exists.
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.set_owners(Owners::Me, cx));
    });
    cx.run_until_parked();
    assert_eq!(threads_under(&window, cx, "Threads"), [today, yesterday]);
    assert_eq!(
        SidebarSettings::load(env.settings_file()).list.owners,
        Owners::Me
    );
}

#[gpui::test]
fn the_grouping_can_change_with_only_pinned_threads_or_an_empty_list(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.set_thread_pinned(thread, true).await.unwrap();
        }))
        .unwrap();
    std::fs::write(
        env.settings_file(),
        r#"{ "thread_list": { "group_by": "owner" } }"#,
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    assert_eq!(section_labels(&window, cx), ["Pinned"]);
    open_filter_menu(cx, "pinned");
    choose(cx, "filter-group-by");
    choose(cx, "filter-group-by-tag");
    assert_eq!(
        SidebarSettings::load(env.settings_file()).list.group_by,
        GroupBy::Tag
    );

    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.archive_thread(thread).await.unwrap();
        }))
        .unwrap();
    until(cx, |cx| section_labels(&window, cx).is_empty());
    choose(cx, "thread-list-filter");
    until(cx, |cx| shows(cx, "thread-list-filter-menu".to_owned()));
    choose(cx, "filter-group-by");
    choose(cx, "filter-group-by-state");
    assert_eq!(section_labels(&window, cx), ["Archive"]);
}

#[gpui::test]
fn pinned_unread_and_bookmarks_show_when_a_thread_is_in_them(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.server.reply(answer("Done."));
    let read = env.answered("Read me");
    let unread = env.answered("Leave me");
    // The section is experimental in the reference, and off unless the setting turns it on.
    std::fs::write(env.settings_file(), r#"{ "unread_section": true }"#).unwrap();
    let (window, cx) = env.open(cx);
    // Both turns ended while nobody looked.
    assert_eq!(section_labels(&window, cx), ["Unread", "Projects"]);
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(read, cx));
    });
    // The opened thread stays in "Unread" until another one is opened.
    until(cx, |_| !env.is_unread(read));
    cx.run_until_parked();
    assert_eq!(threads_under(&window, cx, "Unread"), [unread, read]);

    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.set_thread_pinned(unread, true).await.unwrap();
            runtime.set_thread_bookmarked(read, true).await.unwrap();
        }))
        .unwrap();
    until(cx, |cx| shows(cx, "section-pinned".to_owned()));
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(unread, cx));
    });
    until(cx, |cx| {
        section_labels(&window, cx) == ["Pinned", "Bookmarks", "Projects"]
    });
    assert_eq!(threads_under(&window, cx, "Pinned"), [unread]);
    assert_eq!(threads_under(&window, cx, "Bookmarks"), [read]);
    assert_eq!(threads_under(&window, cx, "Projects"), [read]);
    assert!(shows(cx, format!("bookmark-thread-{read}")));
}

#[gpui::test]
fn unread_threads_stay_in_their_project_while_the_unread_section_is_off(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let unread = env.answered("Leave me");
    let (window, cx) = env.open(cx);

    assert_eq!(section_labels(&window, cx), ["Projects"]);
    assert_eq!(threads_under(&window, cx, "Projects"), [unread]);
    assert!(shows(cx, format!("thread-status-unread-{unread}")));
}

#[gpui::test]
fn the_limit_per_project_hides_the_last_threads_until_show_more(cx: &mut TestAppContext) {
    // The Threads section, without a project, keeps all its threads (L54).
    let clock = Arc::new(FixedClock::at(Timestamp::from_millis(1_000)));
    let env = Env::with(|options| options.with_clock(Arc::clone(&clock)));
    let mut threads = Vec::new();
    let mut project_threads = Vec::new();
    for _ in 0..6 {
        threads.push(env.without_project());
        env.server.reply(answer("Done."));
        project_threads.push(env.answered("Project thread"));
        clock.advance(1_000);
    }
    let oldest = threads[0];
    let project_oldest = project_threads[0];
    let project = env.summary(project_oldest).thread.workspace_id;
    let more_project = format!("more-threads-{project}");
    let (window, cx) = env.open(cx);
    assert_eq!(threads_under(&window, cx, "Threads").len(), 6);

    open_filter_menu(cx, "projects");
    choose(cx, "filter-threads-per-project");
    assert!(shows(
        cx,
        "filter-threads-per-project-all-checked".to_owned()
    ));
    choose(cx, "filter-threads-per-project-5");

    until(cx, |cx| shows(cx, more_project.clone()));
    assert_eq!(threads_under(&window, cx, "Threads").len(), 6);
    assert!(shows(cx, row(oldest)));
    assert!(!shows(cx, "more-threads-threads".to_owned()));
    assert_eq!(
        threads_under(&window, cx, "Projects"),
        project_threads[1..]
            .iter()
            .rev()
            .copied()
            .collect::<Vec<_>>()
    );
    assert!(shows(cx, more_project.clone()));
    assert_eq!(
        SidebarSettings::load(env.settings_file())
            .list
            .threads_per_project,
        Some(5)
    );

    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, trama_app::Sidebar::toggle_filter_menu);
    });
    until(cx, |cx| !shows(cx, "thread-list-filter-menu".to_owned()));
    choose(cx, &more_project);
    until(cx, |cx| shows(cx, row(project_oldest)));
    assert_eq!(threads_under(&window, cx, "Threads").len(), 6);
    // "Show more" leaves the setting as it was.
    assert_eq!(
        SidebarSettings::load(env.settings_file())
            .list
            .threads_per_project,
        Some(5)
    );
    choose(cx, &more_project);
    until(cx, |cx| !shows(cx, row(project_oldest)));
}

#[gpui::test]
fn the_filter_menu_lists_each_limit_in_its_submenu_and_fits_a_short_window(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.answered("Project thread");
    let (_window, cx) = env.open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(780.)));

    open_filter_menu(cx, "projects");
    choose(cx, "filter-threads-per-project");

    let menu = bounds(cx, "thread-list-filter-menu".to_owned());
    assert!(
        menu.bottom() <= gpui::px(780.),
        "the menu scrolls inside the window: {menu:?}"
    );
    let submenu = bounds(cx, "filter-threads-per-project-submenu".to_owned());
    assert!(
        submenu.bottom() <= gpui::px(780.),
        "the submenu fits the window: {submenu:?}"
    );
    let five = bounds(cx, "filter-threads-per-project-5".to_owned());
    let ten = bounds(cx, "filter-threads-per-project-10".to_owned());
    assert!(five.origin.y < ten.origin.y, "one choice per row");
}

#[gpui::test]
fn dragging_a_thread_moves_it_and_the_order_stays(cx: &mut TestAppContext) {
    let clock = Arc::new(FixedClock::at(Timestamp::from_millis(1_000)));
    let env = Env::with(|options| options.with_clock(Arc::clone(&clock)));
    let oldest = env.without_project();
    clock.advance(1_000);
    let middle = env.without_project();
    clock.advance(1_000);
    let newest = env.without_project();
    let (window, cx) = env.open(cx);
    assert_eq!(
        threads_under(&window, cx, "Threads"),
        [newest, middle, oldest]
    );

    drag(cx, oldest, newest);
    until(cx, |cx| {
        threads_under(&window, cx, "Threads") == [oldest, newest, middle]
    });

    assert_eq!(
        threads_under(&window, cx, "Threads"),
        [oldest, newest, middle]
    );
    assert_eq!(
        SidebarSettings::load(env.settings_file()).list.sort_by,
        SortBy::Manual
    );
    // The runtime keeps the order, for a reread and for the next opening.
    until(cx, |_| {
        env.summary_anywhere(oldest).manual_position == Some(0)
            && env.summary_anywhere(middle).manual_position == Some(2)
    });
    window.update(cx, |window, cx| {
        window.sidebar().update(cx, trama_app::Sidebar::reload);
    });
    cx.run_until_parked();
    assert_eq!(
        threads_under(&window, cx, "Threads"),
        [oldest, newest, middle]
    );
}

#[gpui::test]
fn the_first_drag_preserves_other_lists_and_pinned_has_its_own_order(cx: &mut TestAppContext) {
    let clock = Arc::new(FixedClock::at(Timestamp::from_millis(1_000)));
    let env = Env::with(|options| options.with_clock(Arc::clone(&clock)));
    for _ in 0..3 {
        env.server.reply(answer("Done."));
    }
    let older = env.answered("Older");
    clock.advance(1_000);
    let newer = env.answered("Newer");
    clock.advance(1_000);
    env.prompt(older, "Follow up");
    let loose_older = env.without_project();
    clock.advance(1_000);
    let loose_newer = env.without_project();
    std::fs::write(
        env.settings_file(),
        r#"{ "thread_list": { "sort_by": "last_prompted" } }"#,
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    assert_eq!(threads_under(&window, cx, "Projects"), [older, newer]);
    assert_eq!(
        threads_under(&window, cx, "Threads"),
        [loose_newer, loose_older]
    );

    let runtime = env.runtime().clone();
    let set_pinned = |thread, pinned| {
        env.tokio
            .block_on(runtime.set_thread_pinned(thread, pinned))
            .unwrap();
    };
    set_pinned(older, true);
    set_pinned(newer, true);
    until(cx, |cx| {
        threads_under(&window, cx, "Pinned") == [older, newer]
    });
    drag(cx, newer, older);
    until(cx, |cx| {
        threads_under(&window, cx, "Pinned") == [newer, older]
    });
    assert_eq!(
        SidebarSettings::load(env.settings_file()).list.sort_by,
        SortBy::LastPrompted
    );
    set_pinned(older, false);
    set_pinned(newer, false);
    until(cx, |cx| {
        threads_under(&window, cx, "Projects") == [older, newer]
    });

    drag(cx, loose_older, loose_newer);
    until(cx, |cx| {
        threads_under(&window, cx, "Threads") == [loose_older, loose_newer]
    });
    assert_eq!(threads_under(&window, cx, "Projects"), [older, newer]);

    set_pinned(older, true);
    set_pinned(newer, true);
    until(cx, |cx| {
        threads_under(&window, cx, "Pinned") == [newer, older]
    });
    drag(cx, older, newer);
    until(cx, |cx| {
        threads_under(&window, cx, "Pinned") == [older, newer]
    });
    drag(cx, newer, older);
    until(cx, |cx| {
        threads_under(&window, cx, "Pinned") == [newer, older]
    });
    set_pinned(older, false);
    set_pinned(newer, false);
    until(cx, |cx| {
        threads_under(&window, cx, "Projects") == [older, newer]
    });

    set_pinned(older, true);
    until(cx, |cx| threads_under(&window, cx, "Pinned") == [older]);
    drag(cx, loose_newer, loose_older);
    until(cx, |cx| {
        threads_under(&window, cx, "Threads") == [loose_newer, loose_older]
    });
    set_pinned(older, false);
    until(cx, |cx| {
        threads_under(&window, cx, "Projects") == [older, newer]
    });
}

fn unread_row() -> ThreadRow {
    ThreadRow {
        id: ThreadId::new(),
        checkout_id: trama_core::CheckoutId::new(),
        title: "A thread".to_owned(),
        status: ThreadStatus::Idle,
        mutation_version: trama_core::MutationVersion::INITIAL,
        waiting_on: None,
        unread: true,
        parent: None,
        depth: 0,
        has_children: false,
        marks: Marks::default(),
        without_project: true,
        kind: None,
        times: Times {
            created: Timestamp::from_millis(1_000),
            last_prompted: None,
            last_response: None,
        },
        tags: Vec::new(),
        background_terminals: 0,
        progress: trama_runtime::Progress::Started,
    }
}

#[test]
fn sidebar_project_order_changes_only_the_projects_section() {
    let [alpha, beta] = [WorkspaceId::new(), WorkspaceId::new()];
    let project = |id| {
        let mut pinned = unread_row();
        pinned.marks.pinned = true;
        pinned.marks.bookmarked = true;
        let unread = unread_row();
        let mut regular = unread_row();
        regular.unread = false;
        Project {
            id,
            name: "project".to_owned(),
            threads: vec![pinned, unread, regular],
        }
    };
    let data = SidebarData {
        projects: vec![project(alpha), project(beta)],
        ..SidebarData::default()
    };
    let outside_projects = |settings: &ThreadListSettings| {
        listed(&data, settings, None)
            .into_iter()
            .filter(|(label, _)| label != "Projects")
            .collect::<Vec<_>>()
    };
    for group_by in [
        GroupBy::Project,
        GroupBy::Time,
        GroupBy::State,
        GroupBy::Owner,
        GroupBy::Tag,
    ] {
        let mut settings = ThreadListSettings {
            group_by,
            unread_section: true,
            ..ThreadListSettings::default()
        };
        let before = outside_projects(&settings);
        settings.project_order = vec![beta, alpha];
        assert_eq!(outside_projects(&settings), before, "{group_by:?}");
    }
}

/// The titles of the sections and their top-level threads.
fn listed(
    data: &SidebarData,
    settings: &ThreadListSettings,
    selected: Option<ThreadId>,
) -> Vec<(String, Vec<ThreadId>)> {
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();
    thread_list::sections(data, settings, None, selected, &now)
        .iter()
        .map(|section| {
            let ids = section
                .blocks
                .iter()
                .flat_map(|block| thread_list::ids(&block.threads))
                .collect();
            (section.label.clone(), ids)
        })
        .collect()
}

#[test]
fn nested_activity_moves_the_parent_in_time_but_does_not_change_its_creation() {
    let (parent, mut child) = (unread_row(), unread_row());
    child.depth = 1;
    child.parent = Some(parent.id);
    let today: jiff::Zoned = "2026-11-25T08:00:00+00:00[UTC]".parse().unwrap();
    let today = Timestamp::from_millis(today.timestamp().as_millisecond());
    child.times.last_prompted = Some(today);
    child.times.last_response = Some(today);
    let data = SidebarData {
        threads: vec![parent.clone(), child],
        ..SidebarData::default()
    };
    let settings = |sort_by| ThreadListSettings {
        group_by: GroupBy::Time,
        sort_by,
        ..ThreadListSettings::default()
    };
    for sort in [SortBy::LastPrompted, SortBy::LastResponse] {
        assert_eq!(
            listed(&data, &settings(sort), None),
            [("Today".to_owned(), vec![parent.id])]
        );
    }
    assert_eq!(
        listed(&data, &settings(SortBy::Creation), None),
        [("January 1970".to_owned(), vec![parent.id])]
    );
}

#[test]
fn a_child_without_an_answer_does_not_move_its_parents_last_response() {
    let (mut parent, mut child) = (unread_row(), unread_row());
    parent.times.last_response = Some(Timestamp::from_millis(1_000));
    child.depth = 1;
    child.parent = Some(parent.id);
    child.times.created = Timestamp::from_millis(1_795_608_000_000);
    let data = SidebarData {
        threads: vec![parent.clone(), child],
        ..SidebarData::default()
    };
    let settings = ThreadListSettings {
        group_by: GroupBy::Time,
        sort_by: SortBy::LastResponse,
        ..ThreadListSettings::default()
    };
    assert_eq!(
        listed(&data, &settings, None),
        [("January 1970".to_owned(), vec![parent.id])]
    );
}

#[test]
fn the_open_thread_stays_in_its_place_even_when_unread() {
    let (open, other) = (unread_row(), unread_row());
    let data = SidebarData {
        threads: vec![open.clone(), other.clone()],
        ..SidebarData::default()
    };
    let settings = ThreadListSettings {
        unread_section: true,
        ..ThreadListSettings::default()
    };

    assert_eq!(
        listed(&data, &settings, Some(open.id)),
        [
            ("Unread".to_owned(), vec![other.id]),
            ("Threads".to_owned(), vec![open.id]),
        ]
    );
}

#[test]
fn without_the_unread_section_the_unread_threads_stay_in_their_place() {
    let (first, second) = (unread_row(), unread_row());
    let data = SidebarData {
        threads: vec![first.clone(), second.clone()],
        ..SidebarData::default()
    };

    assert_eq!(
        listed(&data, &ThreadListSettings::default(), None),
        [("Threads".to_owned(), vec![first.id, second.id])]
    );
}
