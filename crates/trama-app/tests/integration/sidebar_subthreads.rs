//! The child threads in the sidebar (#144, L53): which kinds of child thread show
//! (`thread_list.subthreads`) and the limit of direct children under each parent with its own
//! "Show more" (`thread_list.subthreads_per_thread`), both from the "Subthreads" part of the filter
//! menu.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashSet;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::sidebar::Row;
use trama_app::sidebar_data::{Marks, SidebarData, ThreadRow, Times};
use trama_app::sidebar_settings::SidebarSettings;
use trama_app::thread_list::{
    self, Flat, SortBy, SubthreadFilter, SubthreadVisibility, ThreadListSettings,
};
use trama_core::{ThreadId, ThreadStatus, Timestamp};
use trama_runtime::ChildKind;

use crate::common::{Env, answer, bounds, shows, until};

fn row(id: ThreadId, parent: Option<ThreadId>, kind: Option<ChildKind>) -> ThreadRow {
    ThreadRow {
        id,
        checkout_id: trama_core::CheckoutId::new(),
        title: "A thread".to_owned(),
        status: ThreadStatus::Idle,
        mutation_version: trama_core::MutationVersion::INITIAL,
        waiting_on: None,
        unread: false,
        parent,
        depth: usize::from(parent.is_some()),
        has_children: false,
        marks: Marks::default(),
        without_project: true,
        kind,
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

/// The threads under "Threads" as the sidebar lists them, with their depth.
fn listed(data: &SidebarData, settings: &ThreadListSettings) -> Vec<(ThreadId, usize, bool)> {
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();
    let mut rows = Vec::new();
    for section in thread_list::sections(data, settings, None, None, &now) {
        if section.label != "Threads" {
            continue;
        }
        for block in section.blocks {
            thread_list::flatten(&block.threads, 0, &mut rows);
        }
    }
    rows.into_iter()
        .map(|row| (row.id, row.depth, row.has_children))
        .collect()
}

#[test]
fn a_hidden_kind_of_child_thread_leaves_the_sidebar_with_the_threads_below_it() {
    let parent = ThreadId::new();
    let (plain, below_plain, review, subagent) = (
        ThreadId::new(),
        ThreadId::new(),
        ThreadId::new(),
        ThreadId::new(),
    );
    let mut nested = row(below_plain, Some(plain), Some(ChildKind::Subagent));
    nested.depth = 2;
    nested.marks.bookmarked = true;
    let mut bookmarked = row(review, Some(parent), Some(ChildKind::Review));
    bookmarked.marks.bookmarked = true;
    let data = SidebarData {
        threads: vec![
            row(parent, None, None),
            row(plain, Some(parent), Some(ChildKind::Plain)),
            nested,
            bookmarked,
            row(subagent, Some(parent), Some(ChildKind::Subagent)),
        ],
        ..SidebarData::default()
    };
    let mut settings = ThreadListSettings::default();
    assert_eq!(
        listed(&data, &settings),
        [
            (parent, 0, true),
            (plain, 1, true),
            (below_plain, 2, false),
            (review, 1, false),
            (subagent, 1, false),
        ]
    );

    settings.subthreads = settings.subthreads.with(SubthreadFilter::Plain, false);
    assert_eq!(
        listed(&data, &settings),
        [(parent, 0, true), (review, 1, false), (subagent, 1, false)]
    );
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();
    let sections = thread_list::sections(&data, &settings, None, None, &now);
    let bookmarks = &sections[0];
    assert_eq!(bookmarks.label, "Bookmarks");
    assert_eq!(thread_list::ids(&bookmarks.blocks[0].threads), [review]);

    settings.subthreads = SubthreadVisibility::default()
        .with(SubthreadFilter::Reviews, false)
        .with(SubthreadFilter::Subagents, false);
    assert_eq!(
        listed(&data, &settings),
        [(parent, 0, true), (plain, 1, false)]
    );
    let labels: Vec<String> = thread_list::sections(&data, &settings, None, None, &now)
        .into_iter()
        .map(|section| section.label)
        .collect();
    assert_eq!(
        labels,
        ["Threads"],
        "the hidden review leaves Bookmarks too"
    );

    settings.subthreads = settings.subthreads.with(SubthreadFilter::Plain, false);
    assert_eq!(listed(&data, &settings), [(parent, 0, false)]);
}

#[test]
fn the_limit_of_children_cuts_each_parent_in_its_order_until_show_more() {
    let parent = ThreadId::new();
    let children: Vec<ThreadId> = (0..6).map(|_| ThreadId::new()).collect();
    let mut rows = vec![row(parent, None, None)];
    rows.extend(
        children
            .iter()
            .map(|child| row(*child, Some(parent), Some(ChildKind::Plain))),
    );
    rows[6].times.last_response = Some(Timestamp::from_millis(2_000));
    let data = SidebarData {
        threads: rows,
        ..SidebarData::default()
    };
    let settings = ThreadListSettings {
        sort_by: SortBy::LastResponse,
        subthreads_per_thread: Some(5),
        ..ThreadListSettings::default()
    };
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();
    let section = thread_list::sections(&data, &settings, None, None, &now)
        .pop()
        .unwrap();
    let flat = |shown_all: &HashSet<ThreadId>| {
        let mut flat = Vec::new();
        thread_list::flatten_limited(
            &section.blocks[0].threads,
            settings.subthreads_per_thread,
            shown_all,
            &mut flat,
        );
        flat
    };

    let cut = flat(&HashSet::new());
    let threads: Vec<ThreadId> = cut
        .iter()
        .filter_map(|entry| match entry {
            Flat::Thread(row) => Some(row.id),
            Flat::MoreChildren { .. } => None,
        })
        .collect();
    assert_eq!(threads[0], parent);
    assert_eq!(threads[1], children[5]);
    assert_eq!(threads[2..], children[..4]);
    assert_eq!(
        cut.last(),
        Some(&Flat::MoreChildren {
            parent,
            depth: 1,
            hidden: 1,
            expanded: false,
        })
    );

    let all = flat(&HashSet::from([parent]));
    assert_eq!(all.len(), 8);
    assert!(matches!(
        all.last(),
        Some(Flat::MoreChildren {
            expanded: true,
            hidden: 1,
            ..
        })
    ));
}

fn sidebar_threads(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Thread { row, .. } => Some(row.id),
                _ => None,
            })
            .collect()
    })
}

fn click(cx: &mut VisualTestContext, selector: String) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn open_filter_menu(cx: &mut VisualTestContext) {
    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    click(cx, "thread-list-filter".to_owned());
    until(cx, |cx| shows(cx, "thread-list-filter-menu".to_owned()));
}

#[gpui::test]
fn the_subthreads_menu_limits_and_filters_the_children_and_keeps_the_choice(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let parent = env.answered("Parent");
    let runtime = env.runtime().clone();
    let forks: Vec<ThreadId> = env
        .tokio
        .block_on(env.host.spawn(async move {
            let mut forks = Vec::new();
            for _ in 0..11 {
                forks.push(runtime.fork_thread(parent, None).await.unwrap().id);
            }
            forks
        }))
        .unwrap();
    let (window, cx) = env.open(cx);
    click(cx, format!("thread-children-{parent}"));
    // A new instance shows 10 children under each parent, as the reference's print 25 (#180).
    let more = format!("more-child-threads-{parent}");
    until(cx, |cx| shows(cx, format!("thread-{}", forks[9])));
    until(cx, |cx| shows(cx, more.clone()));
    assert_eq!(sidebar_threads(&window, cx).len(), 11);
    assert!(!shows(cx, format!("thread-{}", forks[10])));

    open_filter_menu(cx);
    click(cx, "filter-subthreads-per-thread".to_owned());
    until(cx, |cx| {
        shows(cx, "filter-subthreads-per-thread-10-checked".to_owned())
    });
    click(cx, "filter-subthreads-per-thread-5".to_owned());

    until(cx, |cx| sidebar_threads(&window, cx).len() == 6);
    assert!(shows(cx, more.clone()));
    assert!(!shows(cx, format!("thread-{}", forks[5])));
    assert_eq!(
        SidebarSettings::load(env.settings_file())
            .list
            .subthreads_per_thread,
        Some(5)
    );
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, trama_app::Sidebar::toggle_filter_menu);
    });
    until(cx, |cx| !shows(cx, "thread-list-filter-menu".to_owned()));
    click(cx, more.clone());
    until(cx, |cx| shows(cx, format!("thread-{}", forks[5])));
    // "Show more" leaves the setting as it was.
    assert_eq!(
        SidebarSettings::load(env.settings_file())
            .list
            .subthreads_per_thread,
        Some(5)
    );

    open_filter_menu(cx);
    click(cx, "filter-subthreads".to_owned());
    until(cx, |cx| {
        shows(cx, "filter-subthreads-plain-checked".to_owned())
    });
    click(cx, "filter-subthreads-plain-checked".to_owned());
    until(cx, |cx| sidebar_threads(&window, cx) == [parent]);
    assert!(!shows(cx, format!("thread-children-{parent}")));
    assert!(!shows(cx, more));
    assert!(shows(cx, "filter-subthreads-plain".to_owned()));
    let kept = SidebarSettings::load(env.settings_file()).list.subthreads;
    assert!(!kept.shows(Some(ChildKind::Plain)));
    assert!(kept.shows(Some(ChildKind::Review)));
    assert!(kept.shows(None), "a top-level thread always shows");
}

#[test]
fn the_merges_filter_hides_the_threads_of_the_merge_button() {
    let (parent, land, plain) = (ThreadId::new(), ThreadId::new(), ThreadId::new());
    let data = SidebarData {
        threads: vec![
            row(parent, None, None),
            row(land, Some(parent), Some(ChildKind::Land)),
            row(plain, Some(parent), Some(ChildKind::Plain)),
        ],
        ..SidebarData::default()
    };
    let mut settings = ThreadListSettings::default();
    assert_eq!(
        listed(&data, &settings),
        [(parent, 0, true), (land, 1, false), (plain, 1, false)]
    );

    settings.subthreads = settings.subthreads.with(SubthreadFilter::Land, false);

    assert_eq!(
        listed(&data, &settings),
        [(parent, 0, true), (plain, 1, false)]
    );
}

#[test]
fn the_subthreads_submenu_names_its_kinds_as_the_reference() {
    // The reference's submenu, as its print 25 shows it (#180): "Merge", not "Merges".
    let labels: Vec<&str> = SubthreadFilter::ALL
        .into_iter()
        .map(SubthreadFilter::label)
        .collect();
    assert_eq!(labels, ["Plain", "Reviews", "Merge", "Subagents"]);
}

#[test]
fn a_new_instance_limits_the_children_of_each_thread_to_ten() {
    assert_eq!(
        ThreadListSettings::default().subthreads_per_thread,
        Some(10)
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert_eq!(
        SidebarSettings::load(file.clone())
            .list
            .subthreads_per_thread,
        Some(10)
    );
    std::fs::write(&file, r#"{"thread_list":{"subthreads_per_thread":"all"}}"#).unwrap();
    assert_eq!(
        SidebarSettings::load(file.clone())
            .list
            .subthreads_per_thread,
        None
    );
    std::fs::write(&file, r#"{"thread_list":{"subthreads_per_thread":7}}"#).unwrap();
    assert_eq!(
        SidebarSettings::load(file).list.subthreads_per_thread,
        Some(10)
    );
}
