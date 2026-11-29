//! What the palette lists for a query, scope and mode, as the reference's sections.

use std::cmp::Reverse;

use jiff::Zoned;
use trama_core::Timestamp;

use super::{Contents, File, SUGGESTED_COMMANDS, Scope};
use crate::search_menu::search_rank;

/// The sections of the palette, as the reference.
pub const RECENT_FILES: &str = "Recent Files";
pub const QUICK_ACTIONS: &str = "Quick Actions";
pub const RECENT_THREADS: &str = "Recent Threads";
pub const THREADS: &str = "Threads";
pub const COMMANDS: &str = "Commands";
pub const FILES: &str = "Files";

/// What the palette says when nothing matches, as the reference.
pub const NO_MATCHES: &str =
    "No matching files, threads, or commands. Hit tab to ask Trama about it.";
pub const NO_THREADS: &str = "No matching threads.";
pub const NO_COMMANDS: &str = "No matching commands.";
pub const NO_FILES: &str = "No matching files.";
pub const TYPE_TO_SEARCH_FILES: &str = "Type to search files.";

/// How many recent files the empty palette shows, as the reference's three.
pub const RECENT_FILES_SHOWN: usize = 3;
/// How many threads the empty palette shows in Recent Threads.
const RECENT_THREADS_SHOWN: usize = 4;
/// How many items of each kind "All" lists for a query.
const PER_SECTION: usize = 6;

/// A row of the palette: a section's title, an item or the text of an empty list. An item points
/// into the palette's contents; a file into the recent files, then the files found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Header(&'static str),
    Thread(usize),
    Command(usize),
    File(usize),
    Empty(&'static str),
}

impl Row {
    /// Whether the row is an item that runs.
    pub const fn selectable(&self) -> bool {
        matches!(self, Self::Thread(_) | Self::Command(_) | Self::File(_))
    }
}

/// What the rows are made from.
#[derive(Debug)]
pub struct Sources<'a> {
    pub scope: Scope,
    pub query: &'a str,
    pub contents: &'a Contents,
    /// The files found for the query.
    pub files: &'a [File],
    /// In the Ask mode, the commands the answer named, if any.
    pub answer: Option<&'a [String]>,
}

/// The rows for the query: the sections of the empty palette, or the matches of the scope.
pub fn rows(sources: &Sources<'_>) -> Vec<Row> {
    if let Some(named) = sources.answer {
        return suggested(sources.contents, named);
    }
    if sources.query.is_empty() {
        return empty_query(sources);
    }
    let threads = matching_threads(sources);
    let commands = matching_commands(sources);
    let files = (0..sources.files.len())
        .map(|index| Row::File(sources.contents.recent_files.len() + index))
        .collect::<Vec<_>>();
    match sources.scope {
        Scope::All => {
            let mut rows = Vec::new();
            for (title, items) in [(COMMANDS, commands), (THREADS, threads), (FILES, files)] {
                if !items.is_empty() {
                    rows.push(Row::Header(title));
                    rows.extend(items.into_iter().take(PER_SECTION));
                }
            }
            or_empty(rows, NO_MATCHES)
        }
        Scope::Threads => or_empty(threads, NO_THREADS),
        Scope::Commands => or_empty(commands, NO_COMMANDS),
        Scope::Files => or_empty(files, NO_FILES),
    }
}

fn or_empty(rows: Vec<Row>, text: &'static str) -> Vec<Row> {
    if rows.is_empty() {
        vec![Row::Empty(text)]
    } else {
        rows
    }
}

fn empty_query(sources: &Sources<'_>) -> Vec<Row> {
    let contents = sources.contents;
    let recent = (0..contents.recent_files.len().min(RECENT_FILES_SHOWN)).map(Row::File);
    match sources.scope {
        Scope::All => {
            let mut rows = Vec::new();
            if !contents.recent_files.is_empty() {
                rows.push(Row::Header(RECENT_FILES));
                rows.extend(recent);
            }
            let quick: Vec<Row> = contents
                .commands
                .iter()
                .enumerate()
                .filter(|(_, command)| command.quick)
                .map(|(index, _)| Row::Command(index))
                .collect();
            if !quick.is_empty() {
                rows.push(Row::Header(QUICK_ACTIONS));
                rows.extend(quick);
            }
            let threads = recent_threads(contents);
            if !threads.is_empty() {
                rows.push(Row::Header(RECENT_THREADS));
                rows.extend(threads);
            }
            rows
        }
        Scope::Threads => or_empty(recent_threads(contents), NO_THREADS),
        Scope::Commands => (0..contents.commands.len()).map(Row::Command).collect(),
        Scope::Files if contents.recent_files.is_empty() => vec![Row::Empty(TYPE_TO_SEARCH_FILES)],
        Scope::Files => std::iter::once(Row::Header(RECENT_FILES))
            .chain(recent)
            .collect(),
    }
}

/// The threads, the most recently active first.
fn recent_threads(contents: &Contents) -> Vec<Row> {
    let mut threads: Vec<usize> = (0..contents.threads.len()).collect();
    threads.sort_by_key(|index| Reverse(contents.threads[*index].active_at));
    threads
        .into_iter()
        .take(RECENT_THREADS_SHOWN)
        .map(Row::Thread)
        .collect()
}

fn matching_threads(sources: &Sources<'_>) -> Vec<Row> {
    ranked(sources.query, &sources.contents.threads, |thread| {
        thread.title.as_str()
    })
    .into_iter()
    .map(Row::Thread)
    .collect()
}

fn matching_commands(sources: &Sources<'_>) -> Vec<Row> {
    ranked(sources.query, &sources.contents.commands, |command| {
        command.label
    })
    .into_iter()
    .map(Row::Command)
    .collect()
}

/// The indexes of the items whose names match the query by the fuzzy search, best first.
fn ranked<T>(query: &str, items: &[T], name: impl Fn(&T) -> &str) -> Vec<usize> {
    let query: String = query.split_whitespace().collect();
    let mut matches: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| search_rank(&query, name(item)).map(|rank| (rank, index)))
        .collect();
    matches.sort();
    matches.into_iter().map(|(_, index)| index).collect()
}

/// The commands the answer named, under their section.
fn suggested(contents: &Contents, named: &[String]) -> Vec<Row> {
    let commands: Vec<Row> = named
        .iter()
        .filter_map(|id| {
            contents
                .commands
                .iter()
                .position(|command| command.id() == id)
        })
        .map(Row::Command)
        .collect();
    if commands.is_empty() {
        return commands;
    }
    std::iter::once(Row::Header(SUGGESTED_COMMANDS))
        .chain(commands)
        .collect()
}

/// The file a row points at: a recent one, or one found.
pub(super) fn file<'a>(contents: &'a Contents, found: &'a [File], index: usize) -> &'a File {
    let recent = contents.recent_files.len();
    if index < recent {
        &contents.recent_files[index]
    } else {
        &found[index - recent]
    }
}

/// The debug selector of an item's row, for the tests and the screenshots.
pub(super) fn selector(row: Row, contents: &Contents, found: &[File]) -> String {
    match row {
        Row::Thread(index) => format!("command-palette-thread-{}", contents.threads[index].id),
        Row::Command(index) => format!("command-palette-command-{}", contents.commands[index].id()),
        Row::File(index) => format!("command-palette-file-{}", file(contents, found, index).path),
        Row::Header(title) => format!("command-palette-header-{title}"),
        Row::Empty(_) => "command-palette-empty".to_owned(),
    }
}

/// The day of the thread's last activity, as the reference's rows: "Today", "Yesterday", or the
/// date.
pub fn day_label(at: Timestamp, now: &Zoned) -> String {
    let Ok(at) = jiff::Timestamp::from_millisecond(at.as_millis()) else {
        return String::new();
    };
    let at = at.to_zoned(now.time_zone().clone());
    let today = now.date();
    if at.date() == today {
        "Today".to_owned()
    } else if today
        .yesterday()
        .is_ok_and(|yesterday| yesterday == at.date())
    {
        "Yesterday".to_owned()
    } else if at.year() == today.year() {
        at.strftime("%b %-d").to_string()
    } else {
        at.strftime("%b %-d, %Y").to_string()
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
