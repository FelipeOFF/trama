//! The revision selector of a file tab (#205, L147), in the GPUI test context: the end of each
//! turn records the thread's tree, and a tab of the latest file offers, beside "Latest", the
//! "Recorded version", which opens in a tab of its own, read only, with how old it is and "View
//! Latest". A tab of a version that is no longer the last turn's marks "Historical revision".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use trama_app::file_pane_state::{Checkouts, StoredNode};
use trama_app::file_tab::{
    FileRef, FileTab, HISTORICAL_REVISION, LATEST, RECORDED_VERSION, RevisionEntry, revision_menu,
};
use trama_app::time_label::{revision_age, revision_time};
use trama_app::{SplitPaneRight, ToggleProjectPanel, TramaWindow};
use trama_core::{ThreadId, Timestamp};

use crate::common::anthropic::{message_end, message_start};
use crate::common::{Env, Reply, answer, held, open_thread, shows, tool_use_block, until};
use crate::file_pane::{active, choose, click, open_in_tree, pane, tabs, write};

/// Opens the thread after its first turn, with the Project panel read; returns the thread too.
fn open_after_a_turn<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, ThreadId, &'a mut VisualTestContext) {
    env.server.reply(answer("Done."));
    open_after_the_turn(env, cx)
}

/// Opens the thread after a first turn whose replies the caller gave the server.
fn open_after_the_turn<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, ThreadId, &'a mut VisualTestContext) {
    let thread = env.answered("Look at the files");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(ToggleProjectPanel);
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.project_panel().read(cx).rows().len() > 1
        })
    });
    (window, thread, cx)
}

const fn entry(label: &'static str, checked: bool, enabled: bool) -> RevisionEntry {
    RevisionEntry {
        label,
        checked,
        enabled,
    }
}

fn entries(tab: &Entity<FileTab>, cx: &VisualTestContext) -> Vec<RevisionEntry> {
    tab.read_with(cx, |tab, _| tab.revision_entries())
}

fn text(tab: &Entity<FileTab>, cx: &VisualTestContext) -> Option<String> {
    tab.read_with(cx, FileTab::text)
}

/// Chooses the enabled entry of the tab's revision menu, counted from the first enabled one.
fn choose_revision(tab: &Entity<FileTab>, entry: usize, cx: &mut VisualTestContext) {
    let menu = cx.update(|window, cx| revision_menu(tab, window, cx));
    choose(&menu, entry, cx);
}

#[gpui::test]
fn the_recorded_version_opens_read_only_in_its_own_tab_with_its_age_and_view_latest(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "from the turn\n");
    let (window, _, cx) = open_after_a_turn(&env, cx);
    fs::write(env.project().join("notes.txt"), "the person's\n").unwrap();
    open_in_tree(&window, cx, "notes.txt");
    let latest = active(&window, cx).unwrap();
    until(cx, |cx| {
        latest.read_with(cx, |tab, _| tab.recorded().is_some())
            && text(&latest, cx).as_deref() == Some("the person's\n")
    });
    assert_eq!(
        entries(&latest, cx),
        [
            entry(LATEST, true, false),
            entry("Before Last Turn", false, true)
        ]
    );
    assert!(shows(cx, "file-revision-selector-trigger".to_owned()));
    assert!(!shows(cx, "file-revision-age".to_owned()));
    // The chevron opens the menu, which reads the recorded version again.
    click(cx, "file-revision-selector-trigger");
    cx.run_until_parked();
    cx.dispatch_action(menu::Cancel);
    cx.run_until_parked();

    choose_revision(&latest, 0, cx);

    until(cx, |cx| tabs(&window, cx).len() == 2);
    let recorded = active(&window, cx).unwrap();
    assert!(recorded.read_with(cx, |tab, _| tab.is_recorded()));
    until(cx, |cx| {
        text(&recorded, cx).as_deref() == Some("from the turn\n")
    });
    assert_eq!(
        entries(&recorded, cx),
        [
            entry(LATEST, false, true),
            entry(RECORDED_VERSION, true, false)
        ]
    );
    assert!(shows(cx, "file-revision-age".to_owned()));
    assert!(!shows(cx, "file-read-only".to_owned()));
    // The pane keeps the latest file only: the recorded version does not come back.
    let kept = pane(&window, cx)
        .unwrap()
        .read_with(cx, |pane, cx| pane.stored(&Checkouts::default(), cx))
        .unwrap();
    let StoredNode::Leaf {
        items,
        active: kept_active,
    } = kept.root
    else {
        panic!("one leaf");
    };
    assert_eq!(
        items
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>(),
        [std::path::PathBuf::from("notes.txt")]
    );
    assert_eq!(kept_active, 0);
    // The recorded version is read only, and the disk keeps the latest.
    cx.simulate_input("typed");
    cx.run_until_parked();
    assert_eq!(text(&recorded, cx).as_deref(), Some("from the turn\n"));
    assert_eq!(
        fs::read_to_string(env.project().join("notes.txt")).unwrap(),
        "the person's\n"
    );

    click(cx, "view-latest-file");

    until(cx, |cx| active(&window, cx).as_ref() == Some(&latest));
    assert_eq!(tabs(&window, cx).len(), 2);
    // The recorded version again activates its tab.
    choose_revision(&latest, 0, cx);
    until(cx, |cx| active(&window, cx).as_ref() == Some(&recorded));
    assert_eq!(tabs(&window, cx).len(), 2);
    // "Latest" in the menu of the recorded version goes back to the latest file.
    choose_revision(&recorded, 0, cx);
    until(cx, |cx| active(&window, cx).as_ref() == Some(&latest));
    assert_eq!(tabs(&window, cx).len(), 2);
}

#[gpui::test]
fn a_file_the_last_turn_did_not_have_shows_no_revision_control(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "old.txt", "old\n");
    let (window, _, cx) = open_after_a_turn(&env, cx);
    open_in_tree(&window, cx, "old.txt");
    let root = active(&window, cx)
        .unwrap()
        .read_with(cx, |tab, _| tab.file().root().unwrap().to_path_buf());
    write(&env.project(), "new.txt", "new\n");

    let pane = pane(&window, cx).unwrap();
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.open(FileRef::local(root, "new.txt".into()), None, window, cx);
        });
    });
    until(cx, |cx| tabs(&window, cx).len() == 2);
    let tab = active(&window, cx).unwrap();
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| {
            tab.recorded().is_some_and(|file| file.content.is_none())
        })
    });

    assert!(!shows(cx, "file-revision-controls".to_owned()));
    assert_eq!(entries(&tab, cx), [entry(LATEST, true, false)]);
}

#[gpui::test]
fn after_a_new_turn_the_open_recorded_version_is_a_historical_revision(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "first\n");
    let (window, thread, cx) = open_after_a_turn(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let latest = active(&window, cx).unwrap();
    until(cx, |cx| {
        latest.read_with(cx, |tab, _| tab.recorded().is_some())
    });
    choose_revision(&latest, 0, cx);
    until(cx, |cx| tabs(&window, cx).len() == 2);
    let first = active(&window, cx).unwrap();

    fs::write(env.project().join("notes.txt"), "second\n").unwrap();
    env.server.reply(answer("Again."));
    env.prompt(thread, "Look again");

    until(cx, |cx| {
        entries(&first, cx)
            == [
                entry(LATEST, false, true),
                entry(RECORDED_VERSION, false, true),
                entry(HISTORICAL_REVISION, true, false),
            ]
    });
    assert_eq!(text(&first, cx).as_deref(), Some("first\n"));
    // The new recorded version opens in a tab of its own.
    choose_revision(&first, 1, cx);
    until(cx, |cx| tabs(&window, cx).len() == 3);
    let second = active(&window, cx).unwrap();
    until(cx, |cx| text(&second, cx).as_deref() == Some("second\n"));
}

#[gpui::test]
fn returning_to_a_thread_updates_the_versions_in_its_open_tabs(cx: &mut TestAppContext) {
    let env = Env::new();
    let other = env.without_project();
    write(&env.project(), "notes.txt", "first\n");
    let (window, thread, cx) = open_after_a_turn(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let latest = active(&window, cx).unwrap();
    until(cx, |cx| {
        latest.read_with(cx, |tab, _| tab.recorded().is_some())
    });
    let first = latest.read_with(cx, |tab, _| tab.recorded().unwrap().state);

    open_thread(&window, other, cx);
    fs::write(env.project().join("notes.txt"), "second\n").unwrap();
    env.server.reply(answer("Again."));
    env.prompt(thread, "Look again");
    open_thread(&window, thread, cx);

    until(cx, |cx| {
        latest.read_with(cx, |tab, _| {
            tab.recorded().is_some_and(|file| file.state != first)
        })
    });
}

#[gpui::test]
fn splitting_a_recorded_tab_opens_the_same_read_only_revision(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "from the turn\n");
    let (window, _, cx) = open_after_a_turn(&env, cx);
    fs::write(env.project().join("notes.txt"), "edited later\n").unwrap();
    open_in_tree(&window, cx, "notes.txt");
    let latest = active(&window, cx).unwrap();
    until(cx, |cx| {
        latest.read_with(cx, |tab, _| tab.recorded().is_some())
    });
    choose_revision(&latest, 0, cx);
    until(cx, |cx| tabs(&window, cx).len() == 2);
    let recorded = active(&window, cx).unwrap();
    let shown = recorded.read_with(cx, |tab, _| tab.shown_revision().unwrap());

    cx.dispatch_action(SplitPaneRight);

    until(cx, |cx| active(&window, cx).as_ref() != Some(&recorded));
    let split = active(&window, cx).unwrap();
    assert_eq!(
        split.read_with(cx, |tab, _| tab.shown_revision()),
        Some(shown)
    );
    until(cx, |cx| {
        text(&split, cx).as_deref() == Some("from the turn\n")
    });
}

#[test]
fn the_age_of_a_recorded_version_reads_as_the_reference() {
    let now = Timestamp::from_millis(1_800_000_000_000);
    let before = |seconds: i64| Timestamp::from_millis(now.as_millis() - seconds * 1000);
    for (seconds, age) in [
        (-5, "Just now"),
        (59, "Just now"),
        (60, "1 minute ago"),
        (119, "1 minute ago"),
        (59 * 60, "59 minutes ago"),
        (3600, "1 hour ago"),
        (23 * 3600, "23 hours ago"),
        (24 * 3600, "Yesterday"),
        (47 * 3600, "Yesterday"),
        (2 * 86_400, "2 days ago"),
        (7 * 86_400, "1 week ago"),
        (29 * 86_400, "4 weeks ago"),
        (30 * 86_400, "1 month ago"),
        (364 * 86_400, "12 months ago"),
        (365 * 86_400, "1 year ago"),
        (800 * 86_400, "2 years ago"),
    ] {
        assert_eq!(revision_age(before(seconds), now), age, "{seconds} s");
    }
    let zone = jiff::tz::TimeZone::UTC;
    let today = jiff::civil::date(2026, 11, 28)
        .at(12, 38, 0, 0)
        .to_zoned(zone.clone())
        .unwrap();
    let at = |month, day, hour, minute| {
        let at = jiff::civil::date(2026, month, day)
            .at(hour, minute, 0, 0)
            .to_zoned(zone.clone())
            .unwrap();
        Timestamp::from_millis(at.timestamp().as_millisecond())
    };
    assert_eq!(revision_time(at(11, 28, 9, 5), &today), "Today at 9:05 AM");
    assert_eq!(
        revision_time(at(11, 27, 23, 0), &today),
        "Yesterday at 11:00 PM"
    );
    assert_eq!(
        revision_time(at(2, 3, 8, 0), &today),
        "Feb 3, 2026 at 8:00 AM"
    );
}

#[gpui::test]
fn the_recorded_version_is_the_file_before_the_agents_edit_in_the_last_turn(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "before the turn\n");
    let edit = json!({
        "path": "notes.txt",
        "edits": [{ "old_string": "before", "new_string": "after" }],
    });
    env.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "edit_file", &edit)
            + &message_end("tool_use", 5),
    ));
    env.server.reply(answer("Edited."));
    let (window, _, cx) = open_after_the_turn(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let latest = active(&window, cx).unwrap();
    until(cx, |cx| {
        latest.read_with(cx, |tab, _| tab.recorded().is_some())
            && text(&latest, cx).as_deref() == Some("after the turn\n")
    });

    choose_revision(&latest, 0, cx);

    until(cx, |cx| tabs(&window, cx).len() == 2);
    let recorded = active(&window, cx).unwrap();
    until(cx, |cx| {
        text(&recorded, cx).as_deref() == Some("before the turn\n")
    });
}

#[test]
fn a_file_without_a_version_from_before_the_last_turn_reads_as_the_reference() {
    assert_eq!(
        trama_app::file_tab::no_version_before_last_turn(std::path::Path::new("src/new.rs")),
        "No version of src/new.rs is available from before the last turn."
    );
}

#[gpui::test]
fn an_open_file_gains_a_recorded_version_while_the_next_turn_runs(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "existing file\n");
    let (window, thread, cx) = open_after_a_turn(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let root = active(&window, cx)
        .unwrap()
        .read_with(cx, |tab, _| tab.file().root().unwrap().to_path_buf());
    write(&env.project(), "new.txt", "added between turns\n");
    let pane = pane(&window, cx).unwrap();
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.open(FileRef::local(root, "new.txt".into()), None, window, cx);
        });
    });
    until(cx, |cx| tabs(&window, cx).len() == 2);
    let latest = active(&window, cx).unwrap();
    until(cx, |cx| {
        latest.read_with(cx, |tab, _| tab.recorded().is_some())
    });
    assert_eq!(entries(&latest, cx), [entry(LATEST, true, false)]);
    let (reply, release) = held("Done.");
    env.server.reply(reply);
    let runtime = env.runtime().clone();
    let sent = env
        .tokio
        .block_on(env.host.spawn(async move {
            runtime
                .prompt_thread(thread, trama_runtime::Prompt::text("Look again"))
                .await
                .unwrap()
        }))
        .unwrap();
    let trama_runtime::Sent::Started(handle) = sent else {
        panic!("the next turn did not start");
    };

    until(cx, |cx| {
        shows(cx, "file-revision-selector-trigger".to_owned())
    });

    release.notify_one();
    env.finish(handle);
}
