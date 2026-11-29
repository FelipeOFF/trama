use std::path::PathBuf;

use trama_core::{ThreadId, Timestamp};

use super::*;
use crate::command_palette::{Command, Thread};
use crate::{NewThread, OpenProject, ToggleSidebar};

const DAY: i64 = 86_400_000;

fn thread(title: &str, active_at: i64) -> Thread {
    Thread {
        id: ThreadId::new(),
        title: title.to_owned(),
        project: Some("trama".to_owned()),
        active_at: Timestamp::from_millis(active_at),
    }
}

fn file(path: &str) -> File {
    File {
        root: PathBuf::from("/work/cortex"),
        path: path.to_owned(),
    }
}

fn contents(recent_files: Vec<File>) -> Contents {
    Contents {
        threads: vec![
            thread("Analyze thread repository", 2 * DAY),
            thread("Hooks e ai-memory", 3 * DAY),
            thread("Ask for current status", DAY),
        ],
        commands: vec![
            Command {
                label: "New Thread",
                action: Box::new(NewThread),
                keys: Some("Command-N".to_owned()),
                quick: true,
            },
            Command {
                label: "Add Project",
                action: Box::new(OpenProject),
                keys: None,
                quick: true,
            },
            Command {
                label: "Toggle Sidebar",
                action: Box::new(ToggleSidebar),
                keys: None,
                quick: false,
            },
        ],
        recent_files,
        thread: None,
        model: None,
    }
}

fn listed(scope: Scope, query: &str, contents: &Contents, files: &[File]) -> Vec<Row> {
    rows(&Sources {
        scope,
        query,
        contents,
        files,
        answer: None,
    })
}

#[test]
fn the_empty_palette_shows_three_recent_files_quick_actions_and_four_recent_threads() {
    let mut contents = contents(["a.md", "b.md", "c.md", "d.md"].map(file).to_vec());
    contents.threads.push(thread("The newest thread", 4 * DAY));
    contents.threads.push(thread("The oldest thread", 0));

    let rows = listed(Scope::All, "", &contents, &[]);

    assert_eq!(
        rows,
        [
            Row::Header(RECENT_FILES),
            Row::File(0),
            Row::File(1),
            Row::File(2),
            Row::Header(QUICK_ACTIONS),
            Row::Command(0),
            Row::Command(1),
            Row::Header(RECENT_THREADS),
            Row::Thread(3),
            Row::Thread(1),
            Row::Thread(0),
            Row::Thread(2),
        ]
    );
    assert_eq!(
        listed(Scope::Threads, "", &contents, &[]),
        [
            Row::Thread(3),
            Row::Thread(1),
            Row::Thread(0),
            Row::Thread(2)
        ]
    );
    assert_eq!(
        listed(Scope::Files, "", &contents, &[]),
        [
            Row::Header(RECENT_FILES),
            Row::File(0),
            Row::File(1),
            Row::File(2)
        ]
    );
}

#[test]
fn without_recent_files_the_empty_palette_leaves_their_section_out() {
    let contents = contents(Vec::new());

    let rows = listed(Scope::All, "", &contents, &[]);

    assert_eq!(rows[0], Row::Header(QUICK_ACTIONS));
    assert_eq!(
        listed(Scope::Files, "", &contents, &[]),
        [Row::Empty(TYPE_TO_SEARCH_FILES)]
    );
}

#[test]
fn a_query_filters_each_kind_by_the_fuzzy_search_and_all_mixes_them() {
    let contents = contents(Vec::new());
    let found = [file("src/thread.rs")];

    assert_eq!(
        listed(Scope::All, "thr", &contents, &found),
        [
            Row::Header(COMMANDS),
            Row::Command(0),
            Row::Header(THREADS),
            Row::Thread(0),
            Row::Header(FILES),
            Row::File(0),
        ]
    );
    assert_eq!(
        listed(Scope::Threads, "hooks", &contents, &found),
        [Row::Thread(1)]
    );
    assert_eq!(
        listed(Scope::Commands, "sidebar", &contents, &found),
        [Row::Command(2)]
    );
    assert_eq!(
        listed(Scope::Files, "thr", &contents, &found),
        [Row::File(0)]
    );
}

#[test]
fn a_query_without_matches_says_so_for_its_scope() {
    let contents = contents(Vec::new());

    assert_eq!(
        listed(Scope::All, "zzz", &contents, &[]),
        [Row::Empty(NO_MATCHES)]
    );
    assert_eq!(
        listed(Scope::Threads, "zzz", &contents, &[]),
        [Row::Empty(NO_THREADS)]
    );
    assert_eq!(
        listed(Scope::Commands, "zzz", &contents, &[]),
        [Row::Empty(NO_COMMANDS)]
    );
    assert_eq!(
        listed(Scope::Files, "zzz", &contents, &[]),
        [Row::Empty(NO_FILES)]
    );
}

#[test]
fn an_answer_lists_the_commands_it_named() {
    let contents = contents(Vec::new());
    let named = ["trama_app::OpenProject".to_owned(), "x::Unknown".to_owned()];

    let rows = rows(&Sources {
        scope: Scope::All,
        query: "how do I add a folder",
        contents: &contents,
        files: &[],
        answer: Some(&named),
    });

    assert_eq!(rows, [Row::Header(SUGGESTED_COMMANDS), Row::Command(1)]);
}

#[test]
fn a_file_shows_its_folder_from_the_checkout() {
    assert_eq!(file(".planning/ROADMAP.md").folder(), "cortex/.planning/");
    assert_eq!(file("AGENTS.md").folder(), "cortex/");
    assert_eq!(file(".planning/ROADMAP.md").name(), "ROADMAP.md");
}

#[test]
fn the_day_of_a_thread_reads_today_yesterday_or_the_date() {
    let now: jiff::Zoned = "2026-11-29T15:00:00[UTC]".parse().unwrap();
    let at = |text: &str| {
        let zoned: jiff::Zoned = text.parse().unwrap();
        Timestamp::from_millis(zoned.timestamp().as_millisecond())
    };

    assert_eq!(day_label(at("2026-11-29T01:00:00[UTC]"), &now), "Today");
    assert_eq!(day_label(at("2026-11-28T23:00:00[UTC]"), &now), "Yesterday");
    assert_eq!(day_label(at("2026-03-04T10:00:00[UTC]"), &now), "Mar 4");
    assert_eq!(
        day_label(at("2025-12-31T10:00:00[UTC]"), &now),
        "Dec 31, 2025"
    );
}
