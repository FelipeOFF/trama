#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn a_word_that_starts_with_an_at_sign_opens_the_mentions() {
    let token = token_at("Read @gui now", 9).unwrap();
    assert_eq!(token.trigger, Trigger::Mention);
    assert_eq!(token.range, 5..9);
    assert_eq!(token.query, "gui");
    assert_eq!(token_at("a@b", 3), None);
    assert_eq!(token_at("@", 1).unwrap().query, "");
}

#[test]
fn a_slash_word_without_another_slash_opens_the_commands() {
    assert_eq!(token_at("/rev", 4).unwrap().trigger, Trigger::Slash);
    assert_eq!(token_at("see /usr/bin", 12), None);
    assert_eq!(token_at("text ", 5), None);
}

#[test]
fn the_caret_must_follow_a_prefix_and_can_be_next_to_unicode() {
    assert_eq!(token_at("text", 0), None);
    assert_eq!(token_at("text @file", 5), None);
    assert_eq!(token_at("é", 2), None);
    assert_eq!(token_at("@é", 2), None);
    assert_eq!(token_at("@é", 3).unwrap().query, "é");
}

fn labels(items: &[Item]) -> Vec<String> {
    items.iter().map(Item::label).collect()
}

fn thread(title: &str) -> ThreadChoice {
    ThreadChoice {
        id: ThreadId::new(),
        title: title.to_owned(),
    }
}

#[test]
fn the_selected_terminal_stays_selected_when_files_arrive() {
    let mut picker = Picker::new(token_at("@n", 2).unwrap());
    picker.selected = Some(Item::NewTerminal);
    let entries = ["notes.md".to_owned()];
    let sources = Sources {
        entries: &entries,
        ..Sources::default()
    };
    let options = items(&picker.token, sources);
    assert_eq!(picker.selected_index(&options), Some(1));
}

#[test]
fn an_at_sign_alone_lists_the_categories_in_the_reference_order() {
    let token = token_at("@", 1).unwrap();
    let threads = [thread("Check the build")];
    let sources = Sources {
        threads: &threads,
        ..Sources::default()
    };

    assert_eq!(
        labels(&items(&token, sources)),
        ["Trama", "Files & Directories", "Threads", "Terminals"]
    );
    let with_account = Sources {
        users: true,
        ..sources
    };
    assert_eq!(
        labels(&items(&token, with_account)),
        [
            "Trama",
            "Users",
            "Files & Directories",
            "Threads",
            "Terminals"
        ]
    );
    assert_eq!(
        items(&token, sources)[0].detail(),
        Some("Ask about using Trama")
    );
    assert_eq!(entries_query(&token), None);
    assert!(!lists_threads(&token));
}

#[test]
fn a_category_lists_only_its_items_and_the_query_after_its_prefix_filters_them() {
    let entries = ["crates/trama-db/tests/".to_owned(), "tag.rs".to_owned()];
    let threads = [thread("Check the build"), thread("Write the notes")];
    let skills = [SkillChoice {
        name: "notes".to_owned(),
        description: "Notes".to_owned(),
    }];
    let sources = Sources {
        entries: &entries,
        threads: &threads,
        skills: &skills,
        ..Sources::default()
    };

    let files = token_at("@file:te", 8).unwrap();
    assert_eq!(entries_query(&files), Some("te"));
    assert_eq!(labels(&items(&files, sources)), ["tests", "tag.rs"]);
    let threads_only = token_at("@thread:notes", 13).unwrap();
    assert!(lists_threads(&threads_only));
    assert_eq!(entries_query(&threads_only), None);
    assert_eq!(labels(&items(&threads_only, sources)), ["Write the notes"]);
    let terminal = token_at("@terminal:", 10).unwrap();
    assert!(items(&terminal, sources).is_empty());
    let none = token_at("@terminal:xyz", 13).unwrap();
    assert!(items(&none, sources).is_empty());
    assert_eq!(empty_text(&none), NO_MATCHING_TERMINALS);
    assert!(items(&token_at("@user:", 6).unwrap(), sources).is_empty());
    assert_eq!(
        empty_text(&token_at("@x", 2).unwrap()),
        NO_MATCHING_MENTIONS
    );
    assert_eq!(
        empty_text(&token_at("/x", 2).unwrap()),
        NO_MATCHING_SLASH_COMMANDS
    );
}

#[test]
fn typing_after_the_at_sign_filters_every_category_at_once() {
    let entries = ["notes/".to_owned()];
    let threads = [thread("Write the notes"), thread("Check the build")];
    let skills = [SkillChoice {
        name: "notes".to_owned(),
        description: "Notes".to_owned(),
    }];
    let sources = Sources {
        entries: &entries,
        threads: &threads,
        skills: &skills,
        ..Sources::default()
    };
    let token = token_at("@notes", 6).unwrap();

    assert_eq!(entries_query(&token), Some("notes"));
    assert!(lists_threads(&token));
    assert_eq!(
        labels(&items(&token, sources)),
        ["/notes", "notes", "Write the notes"]
    );
    assert!(items(&token, sources)[1].is_folder());
    let trama = token_at("@tram", 5).unwrap();
    let searched = Sources {
        entries: &[],
        ..sources
    };
    assert_eq!(labels(&items(&trama, searched)), ["Trama"]);
}

#[test]
fn a_better_thread_match_survives_a_full_page_of_file_matches() {
    let entries: Vec<_> = (0..MATCH_LIMIT)
        .map(|index| format!("notes-{index}.md"))
        .collect();
    let threads = [thread("Notes")];
    let sources = Sources {
        entries: &entries,
        threads: &threads,
        ..Sources::default()
    };
    let token = token_at("@notes", 6).unwrap();

    let found = items(&token, sources);
    assert_eq!(found.len(), MATCH_LIMIT);
    assert_eq!(found[0], Item::Thread(threads[0].clone()));
}

#[test]
fn a_file_shows_its_name_and_its_folder_in_gray() {
    let folder = Item::Entry("crates/trama-db/tests/".to_owned());
    assert_eq!(folder.label(), "tests");
    assert_eq!(folder.detail(), Some("crates/trama-db/"));
    assert_eq!(folder.key(), "crates/trama-db/tests/");
    let top = Item::Entry("README.md".to_owned());
    assert_eq!((top.label().as_str(), top.detail()), ("README.md", None));
    assert!(!top.is_folder());
}

#[test]
fn the_list_keeps_the_best_fifty_matches() {
    let entries: Vec<String> = (0..80).map(|index| format!("file-{index}.md")).collect();
    let sources = Sources {
        entries: &entries,
        ..Sources::default()
    };
    let token = token_at("@file:", 6).unwrap();
    assert_eq!(items(&token, sources).len(), MATCH_LIMIT);
}

fn project(label: &str, dir: Option<&str>) -> ProjectChoice {
    ProjectChoice {
        label: label.to_owned(),
        dir: dir.map(std::path::PathBuf::from),
    }
}

#[test]
fn the_terminals_category_lists_the_projects_of_the_thread_under_new_terminal() {
    let projects = [project("trama", None), project("api", Some("/work/api"))];
    let sources = Sources {
        projects: &projects,
        ..Sources::default()
    };

    let token = token_at("@terminal:", 10).unwrap();
    let found = items(&token, sources);
    assert_eq!(labels(&found), ["trama", "api"]);
    let sections: Vec<_> = found.iter().map(|item| section(&token, item)).collect();
    assert_eq!(sections, [Some(NEW_TERMINAL), Some(NEW_TERMINAL)]);
    let filtered = token_at("@terminal:ap", 12).unwrap();
    assert_eq!(labels(&items(&filtered, sources)), ["api"]);
    // Outside the category the rows have no headings.
    assert_eq!(section(&token_at("@tr", 3).unwrap(), &found[0]), None);
    assert_eq!(
        section(&token_at("/", 1).unwrap(), &Item::Command(Command::Fork)),
        Some("Commands")
    );
}
