//! The context menu of a thread in the sidebar (L32, #143), in the GPUI test context: each item
//! with the reference's text, in the groups and order of the reference's menu (#215), with its
//! shortcut on the right, and what it does to the thread through the runtime, and "Unarchive"
//! in the menu of an archived thread (L53). The shortcuts pin, bookmark, mark and rename the open
//! thread (#215).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Keystroke, Modifiers, MouseButton, VisualTestContext, px};
use trama_app::TramaWindow;
use trama_app::sidebar::{
    DELETE_MESSAGE, DELETE_WITH_FOLDER_MESSAGE, Dialog, MenuItem, UNMERGED_DELETE_MESSAGE,
};
use trama_core::{MergeIndicator, ThreadId};
use trama_db::Db;

use crate::common::{Env, Piece, Reply, answer, anthropic, bounds, open_thread, shows, until};

fn row(thread: ThreadId) -> String {
    format!("thread-{thread}")
}

/// Opens the thread's menu with a right click on its row.
fn open_menu(cx: &mut VisualTestContext, thread: ThreadId) {
    open_row_menu(cx, row(thread));
}

fn open_row_menu(cx: &mut VisualTestContext, selector: String) {
    until(cx, |cx| shows(cx, selector.clone()));
    let at = bounds(cx, selector).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    // A subagent's row has the reference's own menu (#169).
    until(cx, |cx| {
        shows(cx, "sidebar-thread-menu".to_owned())
            || shows(cx, "attached-subagent-context-menu".to_owned())
    });
}

fn open_header_menu(cx: &mut VisualTestContext, thread: ThreadId) {
    open_row_menu(cx, format!("thread-header-title-{thread}"));
}

/// Clicks the element with the selector, once the window shows it.
fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// Opens the thread's menu and clicks the item.
fn choose(cx: &mut VisualTestContext, thread: ThreadId, item: MenuItem) {
    open_menu(cx, thread);
    click(cx, item.selector());
}

fn labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<&'static str> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .thread_menu_items()
            .into_iter()
            .map(|(_, label)| label)
            .collect()
    })
}

fn title_of(window: &Entity<TramaWindow>, thread: ThreadId, cx: &VisualTestContext) -> String {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .thread(thread)
            .unwrap()
            .title
            .clone()
    })
}

/// Waits for the title requests of the turns that ended, so a test's reply goes to its own.
fn wait_titles(env: &Env) {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move { runtime.wait_titles().await }))
        .unwrap();
}

fn db(env: &Env) -> Db {
    Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap()
}

#[gpui::test]
fn the_menu_has_the_items_of_the_reference(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);

    open_menu(cx, thread);

    assert_eq!(
        labels(&window, cx),
        [
            "Share",
            "Fork Thread",
            "Start Review",
            "Rename",
            "Regenerate Title",
            "Pin",
            "Bookmark",
            "Mark as Read",
            "View Details",
            "Copy Options",
            "Auto-tag Thread",
            "More Tags…",
            "Show Tag Names",
            "Archive",
            "Delete",
        ]
    );
    for (item, _) in window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).thread_menu_items()
    }) {
        assert!(shows(cx, item.selector().to_owned()), "{item:?}");
    }
    // The groups of the reference's menu, top to bottom, with a line between two groups and
    // "Tags" over the row of dots.
    let column = [
        MenuItem::Share.selector(),
        "thread-menu-separator-1",
        MenuItem::Fork.selector(),
        MenuItem::Review.selector(),
        "thread-menu-separator-2",
        MenuItem::Rename.selector(),
        MenuItem::RegenerateTitle.selector(),
        "thread-menu-separator-3",
        MenuItem::Pin.selector(),
        MenuItem::Bookmark.selector(),
        MenuItem::Unread.selector(),
        "thread-menu-separator-4",
        MenuItem::ViewDetails.selector(),
        MenuItem::CopyOptions.selector(),
        "thread-menu-separator-5",
        "thread-menu-tags-header",
        "quick-tag-row",
        MenuItem::MoreTags.selector(),
        MenuItem::ShowTagNames.selector(),
        "thread-menu-separator-6",
        MenuItem::Archive.selector(),
        MenuItem::Delete.selector(),
    ];
    let tops: Vec<_> = column
        .iter()
        .map(|selector| bounds(cx, (*selector).to_owned()).origin.y)
        .collect();
    assert!(tops.is_sorted(), "{column:?} at {tops:?}");
    // "Auto-tag Thread" is the button at the end of the dots, and "Manage Tags…" lives in
    // "More Tags…".
    let dots = bounds(cx, "quick-tag-row".to_owned());
    let sparkle = bounds(cx, MenuItem::AutoTag.selector().to_owned());
    let gray = bounds(cx, "quick-tag-gray".to_owned());
    assert!(dots.contains(&sparkle.center()));
    assert!(sparkle.left() > gray.right() && (sparkle.center().y - gray.center().y).abs() < px(1.));
    assert!(!shows(cx, MenuItem::ManageTags.selector().to_owned()));
    click(cx, MenuItem::CopyOptions.selector());
    for selector in [
        "thread-menu-copy-title",
        "thread-menu-copy-content",
        "thread-menu-copy-json",
    ] {
        until(cx, |cx| shows(cx, selector.to_owned()));
    }
}

#[gpui::test]
fn the_menu_shows_the_shortcuts_of_the_reference(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (_window, cx) = env.open(cx);

    open_menu(cx, thread);

    for (item, keys) in [
        (MenuItem::Share, "cmd-shift-s"),
        (MenuItem::Rename, "f2"),
        (MenuItem::Pin, "cmd-alt-p"),
        (MenuItem::Bookmark, "cmd-d"),
        (MenuItem::Unread, "cmd-shift-u"),
        (MenuItem::Archive, "cmd-w"),
    ] {
        let shortcut = bounds(cx, format!("{}-shortcut", item.selector()));
        let row = bounds(cx, item.selector().to_owned());
        assert!(row.contains(&shortcut.center()), "{item:?}");
        assert!(shortcut.center().x > row.center().x, "{item:?}");
        let action = item.action().unwrap();
        let bound = cx
            .update(|window, _| window.highest_precedence_binding_for_action(action.as_ref()))
            .unwrap();
        let bound: Vec<_> = bound
            .keystrokes()
            .iter()
            .map(|key| key.inner().clone())
            .collect();
        assert_eq!(bound, [Keystroke::parse(keys).unwrap()], "{item:?}");
    }
    for item in [
        MenuItem::Fork,
        MenuItem::Review,
        MenuItem::RegenerateTitle,
        MenuItem::ViewDetails,
        MenuItem::CopyOptions,
        MenuItem::MoreTags,
        MenuItem::ShowTagNames,
        MenuItem::Delete,
    ] {
        assert!(
            !shows(cx, format!("{}-shortcut", item.selector())),
            "{item:?}"
        );
    }
}

#[gpui::test]
fn share_stays_grayed_until_the_server(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    open_menu(cx, thread);
    click(cx, MenuItem::Share.selector());
    cx.simulate_keystrokes("cmd-shift-s");
    cx.run_until_parked();

    assert!(shows(cx, "thread-menu-share-disabled".to_owned()));
    assert!(shows(cx, "sidebar-thread-menu".to_owned()));
    assert!(window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).dialog().is_none()
    }));
}

#[gpui::test]
fn the_header_and_sidebar_menus_act_on_the_thread_where_they_open(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let active = env.answered("Check the build");
    let other_project = env.project().with_file_name("second-project");
    std::fs::create_dir(&other_project).unwrap();
    wait_titles(&env);
    env.server.reply(answer("Done."));
    let other_turn = env.start_in(other_project, "Check the other workspace");
    let other = other_turn.thread();
    env.finish(other_turn);
    env.seen(other);
    let (window, cx) = env.open(cx);
    open_thread(&window, active, cx);
    until(cx, |_| !env.is_unread(active));
    window.update(cx, |window, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(trama_app::thread_list::GroupBy::State, cx);
        });
    });

    choose(cx, other, MenuItem::Pin);
    until(cx, |_| env.summary(other).pinned);
    assert!(!env.summary(active).pinned);
    choose(cx, other, MenuItem::Unread);
    until(cx, |_| env.is_unread(other));
    assert!(!env.is_unread(active));

    cx.dispatch_action(trama_app::ToggleSidebar);
    until(cx, |cx| shows(cx, "reopen-sidebar".to_owned()));
    assert!(shows(cx, format!("thread-header-title-{active}")));
    open_header_menu(cx, active);
    assert!(labels(&window, cx).contains(&"Pin"));
    assert!(labels(&window, cx).contains(&"Mark as Unread"));
    click(cx, MenuItem::Pin.selector());
    until(cx, |_| env.summary(active).pinned);
    open_header_menu(cx, active);
    until(cx, |cx| labels(&window, cx).contains(&"Unpin"));
    click(cx, MenuItem::Unread.selector());
    until(cx, |_| env.is_unread(active));
    open_header_menu(cx, active);
    until(cx, |cx| labels(&window, cx).contains(&"Mark as Read"));
    click(cx, MenuItem::Archive.selector());
    let db = db(&env);
    until(cx, |_| db.thread(active).unwrap().archived);
    assert!(!env.summary(other).thread.archived);
    open_header_menu(cx, active);
    until(cx, |cx| {
        labels(&window, cx) == ["View Details", "Copy Options", "Unarchive", "Delete"]
    });
    click(cx, MenuItem::Unarchive.selector());
    until(cx, |_| !db.thread(active).unwrap().archived);
}

#[gpui::test]
fn thread_shortcuts_do_nothing_without_an_open_thread(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Leave this thread closed");
    env.seen(thread);
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, row(thread)));
    assert!(window.read_with(cx, |window, _| window.thread_view().is_none()));

    cx.simulate_keystrokes("cmd-alt-p cmd-d cmd-shift-u f2 cmd-shift-s");

    assert!(window.read_with(cx, |window, cx| {
        window.thread_view().is_none() && window.sidebar().read(cx).renaming().is_none()
    }));
    let summary = env.summary(thread);
    assert!(!summary.pinned && !summary.bookmarked && !env.is_unread(thread));
}

#[gpui::test]
fn the_keys_pin_bookmark_and_mark_the_open_thread(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |_| !env.is_unread(thread));

    cx.simulate_keystrokes("cmd-alt-p");
    until(cx, |cx| shows(cx, "section-pinned".to_owned()));
    assert!(env.summary(thread).pinned);
    cx.simulate_keystrokes("cmd-alt-p");
    until(cx, |cx| !shows(cx, "section-pinned".to_owned()));
    assert!(!env.summary(thread).pinned);

    cx.simulate_keystrokes("cmd-d");
    until(cx, |cx| shows(cx, format!("bookmark-thread-{thread}")));
    assert!(env.summary(thread).bookmarked);
    cx.simulate_keystrokes("cmd-d");
    until(cx, |cx| !shows(cx, format!("bookmark-thread-{thread}")));
    assert!(!env.summary(thread).bookmarked);

    // The key reads the state the sidebar shows, as the menu's item.
    let unread = |cx: &mut VisualTestContext| {
        window.read_with(cx, |window, cx| {
            window
                .sidebar()
                .read(cx)
                .data()
                .thread(thread)
                .is_some_and(|row| row.unread)
        })
    };
    cx.simulate_keystrokes("cmd-shift-u");
    until(cx, |cx| unread(cx) && env.is_unread(thread));
    cx.simulate_keystrokes("cmd-shift-u");
    until(cx, |cx| !unread(cx) && !env.is_unread(thread));
}

#[gpui::test]
fn f2_renames_the_open_thread_with_the_sidebar_closed(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    env.seen(thread);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    cx.dispatch_action(trama_app::ToggleSidebar);
    until(cx, |cx| shows(cx, "reopen-sidebar".to_owned()));
    cx.simulate_keystrokes("f2");
    assert!(shows(cx, format!("header-thread-rename-{thread}")));
    cx.simulate_input("Port the parser");
    cx.simulate_keystrokes("enter");

    until(cx, |cx| title_of(&window, thread, cx) == "Port the parser");
}

#[gpui::test]
fn pin_and_bookmark_put_the_thread_in_their_sections_and_stay(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let other = env.answered("Other");
    env.seen(other);
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, "section-pinned".to_owned()));
    assert!(!shows(cx, "section-bookmarks".to_owned()));

    choose(cx, thread, MenuItem::Pin);
    until(cx, |cx| shows(cx, "section-pinned".to_owned()));
    choose(cx, thread, MenuItem::Bookmark);
    until(cx, |cx| shows(cx, format!("bookmark-thread-{thread}")));

    assert!(env.summary(thread).pinned);
    assert!(env.summary(thread).bookmarked);
    let pinned = bounds(cx, "section-pinned".to_owned()).origin.y;
    let projects = bounds(cx, "section-projects".to_owned()).origin.y;
    let at = bounds(cx, row(thread)).origin.y;
    assert!(pinned < at && at < projects);
    assert!(bounds(cx, row(other)).origin.y > projects);
    assert!(shows(cx, "section-bookmarks".to_owned()));
    assert!(shows(cx, format!("thread-bookmark-indicator-{thread}")));
    open_menu(cx, thread);
    let shown = labels(&window, cx);
    assert!(
        shown.contains(&"Unpin") && shown.contains(&"Remove Bookmark"),
        "{shown:?}"
    );

    click(cx, MenuItem::Pin.selector());
    until(cx, |cx| !shows(cx, "section-pinned".to_owned()));
    choose(cx, thread, MenuItem::Bookmark);
    until(cx, |cx| !shows(cx, "section-bookmarks".to_owned()));
    assert!(!env.summary(thread).pinned);
    assert!(!env.summary(thread).bookmarked);
}

#[gpui::test]
fn mark_as_unread_marks_the_thread_until_mark_as_read(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    db(&env).mark_thread_opened(thread).unwrap();
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, format!("thread-status-unread-{thread}")));

    choose(cx, thread, MenuItem::Unread);

    until(cx, |cx| shows(cx, format!("thread-status-unread-{thread}")));
    assert!(env.is_unread(thread));
    open_menu(cx, thread);
    assert!(labels(&window, cx).contains(&"Mark as Read"));
    click(cx, MenuItem::Unread.selector());
    until(cx, |cx| {
        !shows(cx, format!("thread-status-unread-{thread}"))
    });
    assert!(!env.is_unread(thread));
}

#[gpui::test]
fn rename_edits_the_title_in_the_row(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    env.seen(thread);
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::Rename);
    until(cx, |cx| shows(cx, format!("thread-rename-{thread}")));
    cx.simulate_input("Port the parser");
    cx.simulate_keystrokes("enter");

    until(cx, |cx| title_of(&window, thread, cx) == "Port the parser");
    assert_eq!(
        env.summary(thread).thread.title.as_deref(),
        Some("Port the parser")
    );
    assert!(!shows(cx, format!("thread-rename-{thread}")));

    choose(cx, thread, MenuItem::Rename);
    until(cx, |cx| shows(cx, format!("thread-rename-{thread}")));
    cx.simulate_input("Something else");
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, format!("thread-rename-{thread}")));
    assert_eq!(title_of(&window, thread, cx), "Port the parser");

    choose(cx, thread, MenuItem::Bookmark);
    let bookmark = format!("bookmark-thread-{thread}");
    until(cx, |cx| shows(cx, bookmark.clone()));
    click(cx, "section-projects");
    until(cx, |cx| !shows(cx, row(thread)));
    open_row_menu(cx, bookmark);
    click(cx, MenuItem::Rename.selector());
    until(cx, |cx| shows(cx, format!("thread-rename-{thread}")));
    cx.simulate_input("Review the parser");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        title_of(&window, thread, cx) == "Review the parser"
    });
}

#[gpui::test]
fn regenerate_title_shows_the_wait_and_then_the_new_title(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let json = serde_json::json!({ "title": "Check that the build passes" }).to_string();
    let mut reply = Reply::sse(
        anthropic::message_start("msg_t", 40)
            + &anthropic::text_block(0, &[&json])
            + &anthropic::message_end("end_turn", 30),
    );
    reply
        .body
        .insert(0, Piece::Wait(std::sync::Arc::clone(&release)));
    wait_titles(&env);
    let (window, cx) = env.open(cx);
    env.server.side_reply(reply);

    choose(cx, thread, MenuItem::RegenerateTitle);

    until(cx, |cx| {
        shows(cx, format!("thread-generating-title-{thread}"))
    });
    release.notify_one();
    until(cx, |cx| {
        title_of(&window, thread, cx) == "Check that the build passes"
    });
    until(cx, |cx| {
        !shows(cx, format!("thread-generating-title-{thread}"))
    });
}

#[gpui::test]
fn copy_options_copy_the_title_the_content_and_the_json(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("All green."));
    let thread = env.answered("Check the build");
    wait_titles(&env);
    db(&env)
        .rename_thread(
            thread,
            Some("Check the build"),
            env.summary(thread).thread.mutation_version,
        )
        .unwrap();
    let (_window, cx) = env.open(cx);
    let clipboard = |cx: &VisualTestContext| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };

    open_menu(cx, thread);
    click(cx, MenuItem::CopyOptions.selector());
    click(cx, "thread-menu-copy-title");
    until(cx, |cx| clipboard(cx) == "Check the build");

    open_menu(cx, thread);
    click(cx, MenuItem::CopyOptions.selector());
    click(cx, "thread-menu-copy-content");
    until(cx, |cx| {
        clipboard(cx) == "## User\n\nCheck the build\n\n## Assistant\n\nAll green.\n"
    });

    open_menu(cx, thread);
    click(cx, MenuItem::CopyOptions.selector());
    click(cx, "thread-menu-copy-json");
    until(cx, |cx| clipboard(cx).starts_with('{'));
    let json: serde_json::Value = serde_json::from_str(&clipboard(cx)).unwrap();
    assert_eq!(json["thread"]["id"], thread.to_string());
    assert_eq!(json["thread"]["title"], "Check the build");
    let messages = json["turns"][0]["messages"].as_array().unwrap();
    assert_eq!(messages.first().unwrap()["role"], "user");
    assert_eq!(messages.last().unwrap()["role"], "assistant");
}

#[gpui::test]
fn view_details_shows_the_thread_details(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("All green."));
    let thread = env.answered("<example>Check the build</example>");
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::ViewDetails);

    until(cx, |cx| shows(cx, "thread-details-modal".to_owned()));
    let details = window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).details().cloned().unwrap()
    });
    assert_eq!(
        details.value("Thread ID"),
        Some(thread.to_string().as_str())
    );
    assert_eq!(details.value("Project"), Some("project"));
    assert_eq!(details.value("User messages"), Some("1"));
    assert_eq!(details.value("Assistant messages"), Some("1"));
    assert_eq!(details.value("Model"), Some("claude-opus-5-5"));
    click(cx, "close-thread-details");
    until(cx, |cx| !shows(cx, "thread-details-modal".to_owned()));
}

#[gpui::test]
fn clear_merge_indicators_takes_the_indicator_off_the_row(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    db(&env)
        .set_merge_indicator(thread, Some(MergeIndicator::Merged))
        .unwrap();
    let (window, cx) = env.open(cx);
    assert!(shows(cx, format!("thread-land-result-{thread}-merged")));
    open_menu(cx, thread);
    assert!(labels(&window, cx).contains(&"Clear Merge Indicators"));

    click(cx, MenuItem::ClearMergeIndicators.selector());

    until(cx, |cx| {
        !shows(cx, format!("thread-land-result-{thread}-merged"))
    });
    assert_eq!(env.summary(thread).merge, None);
    open_menu(cx, thread);
    assert!(!labels(&window, cx).contains(&"Clear Merge Indicators"));
}

#[gpui::test]
fn archive_takes_the_thread_out_of_the_sidebar(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let kept = env.answered("Keep");
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    click(cx, &row(thread));

    choose(cx, thread, MenuItem::Archive);

    until(cx, |cx| !shows(cx, row(thread)));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| window.sidebar().read(cx).selected()) == Some(kept)
    });
    assert!(shows(cx, row(kept)));
    assert!(db(&env).thread(thread).unwrap().archived);
}

fn dialog(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Dialog> {
    window.read_with(cx, |window, cx| window.sidebar().read(cx).dialog().cloned())
}

#[gpui::test]
fn delete_asks_first_and_cancel_keeps_the_thread(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::Delete);

    until(cx, |cx| shows(cx, "thread-delete-confirmation".to_owned()));
    assert_eq!(
        dialog(&window, cx),
        Some(Dialog::Delete {
            thread,
            message: DELETE_MESSAGE.to_owned(),
            seal: None,
        })
    );
    click(cx, "dialog-cancel");
    until(cx, |cx| !shows(cx, "thread-delete-confirmation".to_owned()));
    assert!(shows(cx, row(thread)));

    choose(cx, thread, MenuItem::Delete);
    click(cx, "dialog-delete");
    until(cx, |cx| !shows(cx, row(thread)));
    assert!(db(&env).thread(thread).is_err());
}

#[gpui::test]
fn deleting_a_thread_without_a_project_warns_its_files_go_too(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let folder = env.runtime().instance().threads().join(thread.to_string());
    std::fs::write(folder.join("notes.md"), "draft\n").unwrap();
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::Delete);
    until(cx, |cx| shows(cx, "thread-delete-confirmation".to_owned()));
    assert_eq!(
        dialog(&window, cx),
        Some(Dialog::Delete {
            thread,
            message: DELETE_WITH_FOLDER_MESSAGE.to_owned(),
            seal: None,
        })
    );
    click(cx, "dialog-delete");

    until(cx, |cx| !shows(cx, row(thread)));
    assert!(!folder.exists());
}

#[gpui::test]
fn deleting_a_thread_with_unmerged_work_says_what_is_lost_and_discards_once_confirmed(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    std::fs::write(
        env.settings_file(),
        r#"{ "workspace": { "new_thread_checkout": "isolated" } }"#,
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Start");
    let runtime = env.runtime().clone();
    let copy = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { runtime.thread_isolation(thread).await.unwrap() }),
        )
        .unwrap()
        .expect("the thread works in an isolated copy")
        .root;
    std::fs::write(copy.join("notes.md"), "unmerged\n").unwrap();
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::Delete);
    click(cx, "dialog-delete");
    until(cx, |cx| {
        matches!(
            dialog(&window, cx),
            Some(Dialog::Delete { seal: Some(_), .. })
        )
    });
    let Some(Dialog::Delete { message, .. }) = dialog(&window, cx) else {
        unreachable!()
    };
    assert!(
        message.starts_with(UNMERGED_DELETE_MESSAGE) && message.contains("\n- "),
        "{message}"
    );
    assert!(shows(cx, "dialog-discard-and-delete".to_owned()));
    assert!(
        shows(cx, row(thread)),
        "nothing is deleted before the confirmation"
    );

    click(cx, "dialog-discard-and-delete");
    until(cx, |cx| !shows(cx, row(thread)));
    assert!(db(&env).thread(thread).is_err());
    assert!(!copy.exists());
}

#[gpui::test]
fn work_that_changes_after_the_list_is_not_discarded_and_the_new_list_shows(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    std::fs::write(
        env.settings_file(),
        r#"{ "workspace": { "new_thread_checkout": "isolated" } }"#,
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Start");
    let runtime = env.runtime().clone();
    let copy = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { runtime.thread_isolation(thread).await.unwrap() }),
        )
        .unwrap()
        .expect("the thread works in an isolated copy")
        .root;
    std::fs::write(copy.join("notes.md"), "unmerged\n").unwrap();
    let (window, cx) = env.open(cx);
    choose(cx, thread, MenuItem::Delete);
    click(cx, "dialog-delete");
    until(cx, |cx| {
        matches!(
            dialog(&window, cx),
            Some(Dialog::Delete { seal: Some(_), .. })
        )
    });
    let Some(Dialog::Delete {
        seal: Some(seen), ..
    }) = dialog(&window, cx)
    else {
        unreachable!()
    };

    std::fs::write(copy.join("draft.md"), "written after the list\n").unwrap();
    click(cx, "dialog-discard-and-delete");

    until(cx, |cx| {
        matches!(
            dialog(&window, cx),
            Some(Dialog::Delete { seal: Some(seal), .. }) if seal != seen
        )
    });
    let Some(Dialog::Delete { message, .. }) = dialog(&window, cx) else {
        unreachable!()
    };
    assert!(message.starts_with(UNMERGED_DELETE_MESSAGE), "{message}");
    assert!(shows(cx, row(thread)));
    assert!(copy.join("draft.md").exists());

    click(cx, "dialog-discard-and-delete");
    until(cx, |cx| !shows(cx, row(thread)));
    assert!(!copy.exists());
}

#[gpui::test]
fn a_subthread_is_not_deleted_and_the_notice_says_why(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let parent = env.answered("Check the build");
    let mut db = db(&env);
    let version = db.thread(parent).unwrap().mutation_version;
    let child = db
        .child_thread(
            parent,
            &trama_core::external::SessionId::new("child"),
            version,
        )
        .unwrap();
    let (window, cx) = env.open(cx);
    click(cx, &format!("thread-children-{parent}"));

    choose(cx, child.id, MenuItem::Delete);

    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    assert!(matches!(
        dialog(&window, cx),
        Some(Dialog::Notice { message, .. })
            if message == trama_app::sidebar::SUBTHREAD_DELETE_MESSAGE
    ));
    click(cx, "dialog-cancel");
    until(cx, |cx| !shows(cx, "thread-notice".to_owned()));

    choose(cx, parent, MenuItem::Archive);
    until(cx, |cx| !shows(cx, row(parent)));
    choose(cx, child.id, MenuItem::Delete);
    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    assert!(
        matches!(dialog(&window, cx), Some(Dialog::Notice { message, .. })
        if message == trama_app::sidebar::SUBTHREAD_DELETE_MESSAGE)
    );
    assert!(db.thread(child.id).is_ok());
}

#[gpui::test]
fn a_refused_change_says_why_in_a_notice(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::RegenerateTitle);

    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    assert!(matches!(
        dialog(&window, cx),
        Some(Dialog::Notice { title, message })
            if title == "Could not regenerate the title" && message.contains("não tem conversa")
    ));
    click(cx, "dialog-cancel");
    until(cx, |cx| !shows(cx, "thread-notice".to_owned()));
    assert!(!shows(cx, format!("thread-generating-title-{thread}")));
}

#[gpui::test]
fn a_running_thread_is_not_deleted_and_the_notice_says_why(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (reply, release) = crate::common::held("Done.");
    env.server.reply(reply);
    let handle = env.start("Check the build");
    let thread = handle.thread();
    let (window, cx) = env.open(cx);

    choose(cx, thread, MenuItem::Delete);
    click(cx, "dialog-delete");

    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    assert!(matches!(
        dialog(&window, cx),
        Some(Dialog::Notice { title, .. }) if title == "Could not delete thread"
    ));
    assert!(shows(cx, row(thread)));
    release.notify_one();
    env.finish(handle);
}

#[gpui::test]
fn unarchive_brings_an_archived_thread_back_to_the_list(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let status = command
            .current_dir(env.project())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-qm", "Initial", "--allow-empty"]);
    std::fs::write(
        env.settings_file(),
        r#"{ "workspace": { "new_thread_checkout": "isolated" } }"#,
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Archive me");
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.archive_thread(thread).await.unwrap() }),
        )
        .unwrap();
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, format!("thread-{thread}")));
    window.update(cx, |window, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(trama_app::thread_list::GroupBy::State, cx);
        });
    });
    until(cx, |cx| shows(cx, format!("thread-{thread}")));
    click(cx, &row(thread));
    let branch = |cx: &VisualTestContext| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()?
                .read(cx)
                .store()
                .read(cx)
                .place()?
                .branch
                .clone()
        })
    };
    until(cx, |cx| branch(cx).as_deref() == Some("main"));

    open_menu(cx, thread);
    until(cx, |cx| shows(cx, "thread-menu-unarchive".to_owned()));
    assert_eq!(
        labels(&window, cx),
        ["View Details", "Copy Options", "Unarchive", "Delete"]
    );
    click(cx, "thread-menu-unarchive");

    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.sidebar().read(cx).data().thread(thread).is_some()
        })
    });
    assert!(!env.summary(thread).thread.archived);
    until(cx, |cx| {
        branch(cx).is_some_and(|name| name.starts_with("trama/"))
    });

    let other = env.other_runtime();
    env.tokio.block_on(other.archive_thread(thread)).unwrap();
    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::sidebar::REREAD_INTERVAL);
        branch(cx).as_deref() == Some("main")
    });
}
