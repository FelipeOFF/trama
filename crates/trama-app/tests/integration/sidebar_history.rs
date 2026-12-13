//! The History view of the sidebar (#217, `m6-reference-shell.md` §6): the clock and ⌘Y replace
//! the lists with the threads grouped by time, filtered by project and by "Show Archived
//! Threads", with the reference's empty states.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::sidebar::{
    ALL_PROJECTS, NO_ARCHIVED_THREADS, NO_HISTORY_FOR_PROJECT, NO_THREADS_YET, REREAD_INTERVAL, Row,
};
use trama_app::sidebar_data::{Marks, Project, SidebarData, ThreadRow, Times};
use trama_app::sidebar_settings::SidebarSettings;
use trama_app::thread_list::{self, GroupBy, ThreadListSettings};
use trama_core::{
    CheckoutId, FixedClock, MutationVersion, ThreadId, ThreadStatus, Timestamp, WorkspaceId,
};

use crate::common::{Env, answer, bounds, shows, until};

fn now() -> jiff::Zoned {
    "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap()
}

fn at(text: &str) -> Timestamp {
    let zoned: jiff::Zoned = text.parse().unwrap();
    Timestamp::from_millis(zoned.timestamp().as_millisecond())
}

/// A thread created at the time, as the sidebar lists it.
fn thread(created: &str) -> ThreadRow {
    ThreadRow {
        id: ThreadId::new(),
        checkout_id: CheckoutId::new(),
        title: "A thread".to_owned(),
        status: ThreadStatus::Idle,
        mutation_version: MutationVersion::INITIAL,
        waiting_on: None,
        unread: false,
        parent: None,
        depth: 0,
        has_children: false,
        marks: Marks::default(),
        without_project: false,
        kind: None,
        times: Times {
            created: at(created),
            last_prompted: None,
            last_response: None,
        },
        tags: Vec::new(),
        background_terminals: 0,
        progress: trama_runtime::Progress::Started,
    }
}

/// The titles of the sections of the history and their top-level threads.
fn history(data: &SidebarData, settings: &ThreadListSettings) -> Vec<(String, Vec<ThreadId>)> {
    thread_list::history_sections(data, settings, &now())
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

/// Two projects with a thread each, a thread without a project, and an archived thread of each
/// of the first project and of no project.
struct Fixture {
    data: SidebarData,
    alpha: WorkspaceId,
    beta: WorkspaceId,
    in_alpha: ThreadId,
    in_beta: ThreadId,
    loose: ThreadId,
    archived_in_alpha: ThreadId,
    archived_loose: ThreadId,
}

fn fixture() -> Fixture {
    let (alpha, beta) = (WorkspaceId::new(), WorkspaceId::new());
    let in_alpha = thread("2026-11-25T08:00:00+00:00[UTC]");
    let in_beta = thread("2026-11-24T08:00:00+00:00[UTC]");
    let mut loose = thread("2026-11-23T08:00:00+00:00[UTC]");
    loose.without_project = true;
    let archived_in_alpha = thread("2026-11-25T09:00:00+00:00[UTC]");
    let mut archived_loose = thread("2026-10-01T08:00:00+00:00[UTC]");
    archived_loose.without_project = true;
    let mut data = SidebarData {
        projects: vec![
            Project {
                id: alpha,
                name: "alpha".to_owned(),
                threads: vec![in_alpha.clone()],
            },
            Project {
                id: beta,
                name: "beta".to_owned(),
                threads: vec![in_beta.clone()],
            },
        ],
        threads: vec![loose.clone()],
        archived: vec![archived_in_alpha.clone(), archived_loose.clone()],
        ..SidebarData::default()
    };
    data.archived_workspaces.insert(archived_in_alpha.id, alpha);
    Fixture {
        data,
        alpha,
        beta,
        in_alpha: in_alpha.id,
        in_beta: in_beta.id,
        loose: loose.id,
        archived_in_alpha: archived_in_alpha.id,
        archived_loose: archived_loose.id,
    }
}

#[test]
fn the_history_groups_every_thread_by_time_archived_ones_included() {
    let f = fixture();

    assert_eq!(
        history(&f.data, &ThreadListSettings::default()),
        [
            ("Today".to_owned(), vec![f.archived_in_alpha, f.in_alpha]),
            ("Yesterday".to_owned(), vec![f.in_beta]),
            ("This Week".to_owned(), vec![f.loose]),
            ("October".to_owned(), vec![f.archived_loose]),
        ]
    );
}

#[test]
fn the_history_ignores_the_grouping_and_the_pinned_threads_of_the_list() {
    let mut f = fixture();
    f.data.projects[0].threads[0].marks.pinned = true;
    f.data.projects[0].threads[0].marks.bookmarked = true;
    let settings = ThreadListSettings {
        group_by: GroupBy::Project,
        hidden_projects: vec![f.alpha],
        ..ThreadListSettings::default()
    };

    let labels: Vec<_> = history(&f.data, &settings)
        .into_iter()
        .map(|(label, _)| label)
        .collect();

    assert_eq!(labels, ["Today", "Yesterday", "This Week", "October"]);
    assert_eq!(
        history(&f.data, &settings)[0].1,
        [f.archived_in_alpha, f.in_alpha]
    );
}

#[test]
fn show_archived_threads_lists_only_the_archived_ones() {
    let f = fixture();
    let settings = ThreadListSettings {
        history_archived_only: true,
        ..ThreadListSettings::default()
    };

    assert_eq!(
        history(&f.data, &settings),
        [
            ("Today".to_owned(), vec![f.archived_in_alpha]),
            ("October".to_owned(), vec![f.archived_loose]),
        ]
    );
}

#[test]
fn the_project_filter_lists_that_projects_threads_archived_or_not() {
    let f = fixture();
    let alpha = ThreadListSettings {
        history_project: Some(f.alpha),
        ..ThreadListSettings::default()
    };
    let beta = ThreadListSettings {
        history_project: Some(f.beta),
        ..ThreadListSettings::default()
    };

    assert_eq!(
        history(&f.data, &alpha),
        [("Today".to_owned(), vec![f.archived_in_alpha, f.in_alpha])]
    );
    assert_eq!(
        history(&f.data, &beta),
        [("Yesterday".to_owned(), vec![f.in_beta])]
    );
    let archived_alpha = ThreadListSettings {
        history_archived_only: true,
        ..alpha
    };
    assert_eq!(
        history(&f.data, &archived_alpha),
        [("Today".to_owned(), vec![f.archived_in_alpha])]
    );
}

#[test]
fn a_project_without_threads_leaves_the_history_empty() {
    let f = fixture();
    let settings = ThreadListSettings {
        history_project: Some(WorkspaceId::new()),
        ..ThreadListSettings::default()
    };

    assert!(history(&f.data, &settings).is_empty());
}

#[test]
fn the_history_filters_are_kept_in_the_settings_file_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("instance").join("settings.json");
    let mut settings = SidebarSettings::load(file.clone());
    let project = WorkspaceId::new();

    assert_eq!(settings.list.history_project, None);
    assert!(!settings.list.history_archived_only);
    settings.set_history_project(Some(project));
    settings.set_history_archived_only(true);

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["thread_list"]["history_project"], project.to_string());
    assert_eq!(saved["thread_list"]["history_archived_only"], true);
    let again = SidebarSettings::load(file.clone());
    assert_eq!(again.list.history_project, Some(project));
    assert!(again.list.history_archived_only);

    settings.set_history_project(None);
    settings.set_history_archived_only(false);
    let cleared = SidebarSettings::load(file);
    assert_eq!(cleared.list.history_project, None);
    assert!(!cleared.list.history_archived_only);
}

const DAY: i64 = 24 * 60 * 60 * 1000;

/// A thread of every kind the history lists, on a fixed clock: one without a project from
/// yesterday, one archived from yesterday and one without a project from today.
struct Threads {
    env: Env,
    yesterday: ThreadId,
    archived: ThreadId,
    today: ThreadId,
}

fn threads() -> Threads {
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
    clock.advance(1_000);
    let archived = env.without_project();
    clock.advance(DAY - 1_000);
    let today = env.without_project();
    archive(&env, archived);
    Threads {
        env,
        yesterday,
        archived,
        today,
    }
}

fn archive(env: &Env, thread: ThreadId) {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.archive_thread(thread).await }),
        )
        .unwrap()
        .unwrap();
}

/// The sections the sidebar shows, in order, with their threads.
fn listed(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<(String, Vec<ThreadId>)> {
    window.read_with(cx, |window, cx| {
        let mut sections: Vec<(String, Vec<ThreadId>)> = Vec::new();
        for row in window.sidebar().read(cx).rows() {
            match row {
                Row::Section { label, .. } => sections.push((label, Vec::new())),
                Row::Thread { row, .. } | Row::Bookmark(row) => {
                    sections.last_mut().unwrap().1.push(row.id);
                }
                _ => {}
            }
        }
        sections
    })
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn history_open(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> bool {
    window.read_with(cx, |window, cx| window.sidebar().read(cx).history_open())
}

fn empty_message(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> &'static str {
    window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).history_empty_message()
    })
}

fn saved(env: &Env) -> SidebarSettings {
    SidebarSettings::load(env.settings_file())
}

#[gpui::test]
fn the_clock_and_cmd_y_swap_the_lists_for_the_history_by_time(cx: &mut TestAppContext) {
    let Threads {
        env,
        yesterday,
        archived,
        today,
    } = threads();
    let (window, cx) = env.open(cx);
    assert_eq!(
        listed(&window, cx),
        [("Threads".to_owned(), vec![today, yesterday])]
    );
    assert!(!history_open(&window, cx));
    assert!(!shows(cx, "history-header".to_owned()));

    click(cx, "thread-list-history");
    until(cx, |cx| shows(cx, "history-header".to_owned()));
    assert!(history_open(&window, cx));
    assert!(!shows(cx, "section-threads".to_owned()));
    let sections = listed(&window, cx);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0], ("Today".to_owned(), vec![today]));
    assert_eq!(sections[1].0, "Yesterday");
    assert_eq!(sections[1].1, [archived, yesterday]);

    cx.simulate_keystrokes("cmd-y");
    assert!(!history_open(&window, cx));
    assert_eq!(
        listed(&window, cx),
        [("Threads".to_owned(), vec![today, yesterday])]
    );
    cx.simulate_keystrokes("cmd-y");
    until(cx, |cx| shows(cx, "section-today".to_owned()));
    click(cx, "thread-list-history");
    assert!(!history_open(&window, cx));
}

#[gpui::test]
fn cmd_y_with_the_sidebar_hidden_opens_it_on_the_history(cx: &mut TestAppContext) {
    let Threads { env, today, .. } = threads();
    let (window, cx) = env.open(cx);
    cx.simulate_keystrokes("cmd-b");
    assert!(!window.read_with(cx, |window, _| window.sidebar_open()));

    cx.simulate_keystrokes("cmd-y");

    until(cx, |cx| shows(cx, format!("thread-{today}")));
    assert!(window.read_with(cx, |window, _| window.sidebar_open()));
    assert!(history_open(&window, cx));
}

#[gpui::test]
fn history_shortcuts_open_adjacent_rows_including_archived_threads(cx: &mut TestAppContext) {
    let Threads { env, archived, .. } = threads();
    let (window, cx) = env.open(cx);
    cx.simulate_keystrokes("cmd-y");
    until(cx, |cx| shows(cx, format!("thread-{archived}")));
    let order: Vec<_> = listed(&window, cx)
        .into_iter()
        .flat_map(|(_, threads)| threads)
        .collect();
    let first = order[0];
    click(cx, &format!("thread-{first}"));
    until_open(&window, first, cx);

    cx.simulate_keystrokes("alt-cmd-right");
    until_open(&window, archived, cx);
    cx.simulate_keystrokes("alt-cmd-left");
    until_open(&window, first, cx);
}

fn until_open(window: &Entity<TramaWindow>, thread: ThreadId, cx: &mut VisualTestContext) {
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).store().read(cx).thread() == thread)
        })
    });
}

#[gpui::test]
fn an_empty_normal_sidebar_shows_the_reference_placeholder(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, cx) = env.open(cx);

    until(cx, |cx| shows(cx, "sidebar-empty-message".to_owned()));
}

#[gpui::test]
fn the_history_uses_local_midnight(cx: &mut TestAppContext) {
    let zone = jiff::tz::TimeZone::get("America/Sao_Paulo").unwrap();
    let clock = Arc::new(FixedClock::at(at("2026-11-25T02:59:00+00:00[UTC]")));
    let env = Env::with(|options| options.with_clock(clock.clone()).with_time_zone(zone));
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    cx.simulate_keystrokes("cmd-y");
    until(cx, |cx| shows(cx, "section-today".to_owned()));
    clock.advance(60_000);
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        shows(cx, "section-yesterday".to_owned())
    });
    assert_eq!(
        listed(&window, cx),
        [("Yesterday".to_owned(), vec![thread])]
    );
}

#[gpui::test]
fn an_archived_thread_opens_from_the_history_and_offers_to_unarchive_it(cx: &mut TestAppContext) {
    let Threads { env, archived, .. } = threads();
    let (window, cx) = env.open(cx);
    click(cx, "thread-list-history");

    click(cx, &format!("thread-{archived}"));
    until_open(&window, archived, cx);
    let row = bounds(cx, format!("thread-{archived}")).center();
    cx.simulate_mouse_down(row, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(row, gpui::MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "thread-menu-unarchive".to_owned()));
}

#[gpui::test]
fn show_archived_threads_lists_only_the_archived_ones_and_keeps_the_choice(
    cx: &mut TestAppContext,
) {
    let Threads {
        env,
        yesterday,
        archived,
        today,
    } = threads();
    let (window, cx) = env.open(cx);
    click(cx, "thread-list-history");

    click(cx, "history-archive-filter");
    assert_eq!(
        listed(&window, cx),
        [("Yesterday".to_owned(), vec![archived])]
    );
    assert!(saved(&env).list.history_archived_only);

    click(cx, "history-archive-filter");
    let all: Vec<_> = listed(&window, cx)
        .into_iter()
        .flat_map(|(_, threads)| threads)
        .collect();
    assert!(all.contains(&today) && all.contains(&yesterday) && all.contains(&archived));
    assert!(!saved(&env).list.history_archived_only);
}

#[gpui::test]
fn the_project_filter_lists_one_project_and_all_projects_brings_the_rest_back(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let in_alpha = env.answered("In the first project");
    env.server.reply(answer("Done."));
    let other = env.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let handle = env.start_in(other, "In the second project");
    let in_other = handle.thread();
    env.finish(handle);
    let loose = env.without_project();
    let alpha = env.workspace();
    let (window, cx) = env.open(cx);
    click(cx, "thread-list-history");
    let everything: Vec<_> = listed(&window, cx)
        .into_iter()
        .flat_map(|(_, threads)| threads)
        .collect();
    assert_eq!(everything.len(), 3);

    click(cx, "history-project-filter");
    until(cx, |cx| shows(cx, "history-project-all-checked".to_owned()));
    click(cx, &format!("history-project-{alpha}"));
    until(cx, |cx| {
        !window.read_with(cx, |window, cx| {
            window.sidebar().read(cx).history_project_menu_open()
        })
    });
    let only: Vec<_> = listed(&window, cx)
        .into_iter()
        .flat_map(|(_, threads)| threads)
        .collect();
    assert_eq!(only, [in_alpha]);
    assert_eq!(saved(&env).list.history_project, Some(alpha));
    assert!(
        !everything.is_empty() && everything.contains(&in_other) && everything.contains(&loose)
    );

    let previous_focus = cx.update(|window, app| window.focused(app));
    click(cx, "history-project-filter");
    until(cx, |cx| {
        shows(cx, format!("history-project-{alpha}-checked"))
    });
    until(cx, |cx| {
        cx.update(|window, app| {
            window.simulate_next_frame(app);
            window.focused(app) != previous_focus
        })
    });
    cx.simulate_keystrokes("down enter");
    until(cx, |_| saved(&env).list.history_project.is_none());
    let again = listed(&window, cx)
        .into_iter()
        .flat_map(|(_, threads)| threads)
        .count();
    assert_eq!(again, 3);
    assert_eq!(saved(&env).list.history_project, None);
    assert_eq!(ALL_PROJECTS, "All Projects");
}

#[gpui::test]
fn the_empty_history_says_why_it_is_empty_as_the_reference(cx: &mut TestAppContext) {
    let env = Env::new();
    let other = env.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let runtime = env.runtime().clone();
    let workspace = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { runtime.open_workspace(other).await.unwrap() }),
        )
        .unwrap()
        .opened
        .workspace
        .id;
    let (window, cx) = env.open(cx);
    click(cx, "thread-list-history");

    assert_eq!(empty_message(&window, cx), NO_THREADS_YET);
    until(cx, |cx| shows(cx, "sidebar-empty-message".to_owned()));
    click(cx, "history-project-filter");
    click(cx, &format!("history-project-{workspace}"));
    until(cx, |cx| shows(cx, "sidebar-empty-message".to_owned()));
    assert_eq!(empty_message(&window, cx), NO_HISTORY_FOR_PROJECT);
    click(cx, "history-archive-filter");
    assert_eq!(empty_message(&window, cx), NO_ARCHIVED_THREADS);
    click(cx, "history-project-filter");
    click(cx, "history-project-all");
    assert_eq!(empty_message(&window, cx), NO_ARCHIVED_THREADS);
    assert_eq!(listed(&window, cx), []);
}
