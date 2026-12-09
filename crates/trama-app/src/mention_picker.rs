//! The pickers of the composer's prefixes (L40), as the reference's mention picker (#173).
//!
//! `@` at the start of a line or after a space, up to the caret, opens the mentions. `@` alone
//! lists the reference's categories: "Trama" ("Ask about using Trama"), "Users" (only with an
//! account, L14), "Files & Directories", "Threads" and "Terminals". Entering a category types its
//! prefix, as the reference's `@file:`, and lists only its items; typing after the `@` filters
//! every category at once. A file or folder goes into the draft as an exact file mention, which
//! the runtime turns into a link to the checkout's file; a thread and "Ask about using Trama" go
//! as their links, with nothing attached: the agent reads the thread with `read_thread` and loads
//! the built-in `trama-help` skill the link points to (L84, L85). A terminal's screen goes as an
//! attachment. "Terminals" (`@terminal:`) lists the thread's projects under "New Terminal", each
//! opening a shell in its folder, and the open terminals under "Existing Terminals" (#174). `/` opens the commands and the skills, as the
//! reference's slash picker: the last word before the caret starts with `/` and has no other `/`.
//! A command runs at once; a skill goes to the start of the draft as `/name`, which the runtime
//! expands when the message is sent.

use std::{cmp::Reverse, ops::Range, path::PathBuf};

use trama_core::ThreadId;
use trama_fuzzy::score;
use trama_runtime::{PathIndex, TerminalId};

/// The reference's item that asks about the app, "Delta" there.
pub const DOCUMENTATION: &str = "Trama";
pub const DOCUMENTATION_DETAIL: &str = "Ask about using Trama";
/// The reference's item that opens a new terminal.
pub const NEW_TERMINAL: &str = "New Terminal";
/// The reference's heading of the open terminals in "Terminals".
pub const EXISTING_TERMINALS: &str = "Existing Terminals";
/// The reference's texts of a picker with nothing to show.
pub const NO_MATCHING_MENTIONS: &str = "No matching mentions";
pub const NO_MATCHING_SLASH_COMMANDS: &str = "No matching slash commands";
pub const NO_MATCHING_TERMINALS: &str = "No matching terminals";

/// How many items a picker lists, as the reference keeps its best 50 matches.
pub const MATCH_LIMIT: usize = 50;
const SLASH_SECTION_LIMIT: usize = 8;

/// A category of the mentions, in the reference's order after "Trama".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Users,
    Files,
    Threads,
    Terminals,
}

impl Category {
    pub const ALL: [Self; 4] = [Self::Users, Self::Files, Self::Threads, Self::Terminals];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Users => "Users",
            Self::Files => "Files & Directories",
            Self::Threads => "Threads",
            Self::Terminals => "Terminals",
        }
    }

    /// What the category types after the `@`, as the reference's `@file:`.
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Users => "user:",
            Self::Files => "file:",
            Self::Threads => "thread:",
            Self::Terminals => "terminal:",
        }
    }

    /// The category whose prefix starts the query, with the rest of the query.
    pub fn of_query(query: &str) -> Option<(Self, &str)> {
        Self::ALL.into_iter().find_map(|category| {
            query
                .strip_prefix(category.prefix())
                .map(|rest| (category, rest))
        })
    }
}

/// What opened the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// `@`: files, terminals and skills.
    Mention,
    /// `/`: commands and skills.
    Slash,
}

/// The word of the draft the picker completes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub trigger: Trigger,
    /// The whole word in the draft, with its `@` or `/`.
    pub range: Range<usize>,
    /// What the person typed after the `@` or `/`, up to the caret.
    pub query: String,
}

/// The word at the caret of the draft that opens a picker, if there is one.
pub fn token_at(draft: &str, caret: usize) -> Option<Token> {
    let before = draft.get(..caret)?;
    let start = before
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace())
        .map_or(0, |(at, character)| at + character.len_utf8());
    let end = draft[caret..]
        .find(char::is_whitespace)
        .map_or(draft.len(), |at| caret + at);
    let typed = &draft[start..caret];
    let trigger = match typed.as_bytes().first()? {
        b'@' => Trigger::Mention,
        b'/' if !draft[start + 1..end].contains('/') => Trigger::Slash,
        _ => return None,
    };
    Some(Token {
        trigger,
        range: start..end,
        query: typed[1..].to_owned(),
    })
}

/// The commands of the `/` picker the app runs, with the reference's names and descriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Forks the thread through its latest finished turn.
    Fork,
    /// Start Review.
    Review,
    Archive,
    /// "Compact Now" (#151).
    Compact,
    /// "Add Project to Thread" (#150).
    AddProject,
    /// The model selector (#151).
    ChangeModel,
    /// The thinking effort selector (#183).
    SetThinkingLevel,
    /// Shows the introduction that was dismissed for forks (#142).
    ResetForkIntroduction,
}

impl Command {
    pub const ALL: [Self; 8] = [
        Self::Fork,
        Self::Review,
        Self::Archive,
        Self::Compact,
        Self::AddProject,
        Self::ChangeModel,
        Self::SetThinkingLevel,
        Self::ResetForkIntroduction,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Fork => "fork",
            Self::Review => "review",
            Self::Archive => "archive",
            Self::Compact => "compact",
            Self::AddProject => "add-project",
            Self::ChangeModel => "change-model",
            Self::SetThinkingLevel => "set-thinking-level",
            Self::ResetForkIntroduction => "reset-fork-introduction",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fork => "Create an isolated fork with this thread's history",
            Self::Review => "Start a review of this thread",
            Self::Archive => "Archive the current thread",
            Self::Compact => "Compact the thread using soft compaction",
            Self::AddProject => "Add a project to this thread",
            Self::ChangeModel => "Open the model picker",
            Self::SetThinkingLevel => "Change the thinking level",
            Self::ResetForkIntroduction => "Reset Fork Introduction",
        }
    }
}

/// A skill the person can invoke, as the pickers list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillChoice {
    pub name: String,
    pub description: String,
}

/// A terminal of the thread, as the mentions list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalChoice {
    pub id: TerminalId,
    pub label: String,
}

/// A project of the thread a new terminal can open in (#174): its name and its folder, `None`
/// for the thread's own checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub label: String,
    pub dir: Option<PathBuf>,
}

/// A thread the person can mention, with the title the sidebar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadChoice {
    pub id: ThreadId,
    pub title: String,
}

/// An item of a picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// "Trama", "Ask about using Trama": the link to the built-in `trama-help` skill.
    Documentation,
    Category(Category),
    /// A file of the checkout, or a folder, whose path ends with `/`.
    Entry(String),
    Thread(ThreadChoice),
    NewTerminal,
    /// A project of the thread, under "New Terminal": opens a shell in its folder.
    Project(ProjectChoice),
    Terminal(TerminalChoice),
    Skill(SkillChoice),
    Command(Command),
}

impl Item {
    /// The heading of this item in the slash picker.
    pub const fn slash_section(&self) -> Option<&'static str> {
        match self {
            Self::Command(_) => Some("Commands"),
            Self::Skill(_) => Some("Skills"),
            _ => None,
        }
    }

    /// The description shown next to the mention picker when this item is selected.
    pub fn documentation(&self) -> Option<&str> {
        match self {
            Self::Documentation => Some(
                "Use the Trama README and settings reference to answer questions about the app.",
            ),
            Self::Skill(skill) if !skill.description.trim().is_empty() => Some(&skill.description),
            _ => None,
        }
    }

    fn search_name(&self) -> &str {
        match self {
            Self::Documentation => DOCUMENTATION,
            Self::Category(category) => category.title(),
            Self::Entry(path) => path,
            Self::Thread(thread) => &thread.title,
            Self::NewTerminal => NEW_TERMINAL,
            Self::Project(project) => &project.label,
            Self::Terminal(terminal) => &terminal.label,
            Self::Skill(skill) => &skill.name,
            Self::Command(command) => command.name(),
        }
    }

    /// The text of the item's row: a file or folder by its name.
    pub fn label(&self) -> String {
        match self {
            Self::Documentation => DOCUMENTATION.to_owned(),
            Self::Category(category) => category.title().to_owned(),
            Self::Entry(path) => entry_parts(path).1.to_owned(),
            Self::Thread(thread) => thread.title.clone(),
            Self::NewTerminal => NEW_TERMINAL.to_owned(),
            Self::Project(project) => project.label.clone(),
            Self::Terminal(terminal) => terminal.label.clone(),
            Self::Skill(skill) => format!("/{}", skill.name),
            Self::Command(command) => format!("/{}", command.name()),
        }
    }

    /// What tells the item apart from the others of the picker: a file or folder by its path.
    pub fn key(&self) -> String {
        match self {
            Self::Entry(path) => path.clone(),
            Self::Thread(thread) => format!("{}:{}", thread.title, thread.id),
            _ => self.label(),
        }
    }

    /// The muted text after the label: a file's or folder's folder, as `crates/trama-db/`.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Documentation => Some(DOCUMENTATION_DETAIL),
            Self::Entry(path) => Some(entry_parts(path).0).filter(|folder| !folder.is_empty()),
            Self::Skill(skill) => Some(skill.description.as_str()),
            Self::Command(command) => Some(command.description()),
            _ => None,
        }
    }

    /// Whether the item is a folder of the checkout.
    pub fn is_folder(&self) -> bool {
        matches!(self, Self::Entry(path) if path.ends_with('/'))
    }
}

/// A file's or folder's path split into its folder, with the `/` at the end, and its name.
fn entry_parts(path: &str) -> (&str, &str) {
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    match trimmed.rfind('/') {
        Some(at) => (&trimmed[..=at], &trimmed[at + 1..]),
        None => ("", trimmed),
    }
}

/// What the mentions can list besides the commands.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sources<'a> {
    /// The files and folders found for the query.
    pub entries: &'a [String],
    pub threads: &'a [ThreadChoice],
    /// The projects of the thread, its own first, for "New Terminal".
    pub projects: &'a [ProjectChoice],
    pub terminals: &'a [TerminalChoice],
    pub skills: &'a [SkillChoice],
    /// Whether the person has an account, which the mentions of people need (L14).
    pub users: bool,
}

/// What the mentions search the checkout for: the rest of the query in "Files & Directories", or
/// the typed query; `None` while the picker lists the categories or another category.
pub fn entries_query(token: &Token) -> Option<&str> {
    if token.trigger != Trigger::Mention || token.query.is_empty() {
        return None;
    }
    match Category::of_query(&token.query) {
        Some((Category::Files, rest)) => Some(rest),
        Some(_) => None,
        None => Some(&token.query),
    }
}

/// Whether the mentions list the threads for the token.
pub fn lists_threads(token: &Token) -> bool {
    token.trigger == Trigger::Mention
        && !token.query.is_empty()
        && Category::of_query(&token.query)
            .is_none_or(|(category, _)| category == Category::Threads)
}

/// The text of a picker without items: the terminals' own in "Terminals".
pub fn empty_text(token: &Token) -> &'static str {
    match token.trigger {
        Trigger::Slash => NO_MATCHING_SLASH_COMMANDS,
        Trigger::Mention => match Category::of_query(&token.query) {
            Some((Category::Terminals, _)) => NO_MATCHING_TERMINALS,
            _ => NO_MATCHING_MENTIONS,
        },
    }
}

/// What a picker lists for the token, best first: the categories for `@` alone, the items of the
/// category entered, every category's matches for a typed query, or the commands and the skills.
pub fn items(token: &Token, sources: Sources<'_>) -> Vec<Item> {
    let query = token.query.as_str();
    let mut found: Vec<Item> = match token.trigger {
        Trigger::Slash => ranked(query, &Command::ALL, |command| command.name())
            .into_iter()
            .take(SLASH_SECTION_LIMIT)
            .map(|command| Item::Command(*command))
            .chain(
                ranked(query, sources.skills, |skill| skill.name.as_str())
                    .into_iter()
                    .take(SLASH_SECTION_LIMIT)
                    .cloned()
                    .map(Item::Skill),
            )
            .collect(),
        Trigger::Mention if query.is_empty() => std::iter::once(Item::Documentation)
            .chain(
                Category::ALL
                    .into_iter()
                    .filter(|category| *category != Category::Users || sources.users)
                    .map(Item::Category),
            )
            .collect(),
        Trigger::Mention => match Category::of_query(query) {
            Some((Category::Users, _)) => Vec::new(),
            Some((Category::Files, _)) => entries(sources).collect(),
            Some((Category::Threads, rest)) => threads(rest, sources).collect(),
            Some((Category::Terminals, rest)) => return terminals(rest, sources),
            None => all_matches(query, sources),
        },
    };
    found.truncate(MATCH_LIMIT);
    found
}

fn all_matches(query: &str, sources: Sources<'_>) -> Vec<Item> {
    let candidates = entries(sources)
        .chain(sources.threads.iter().cloned().map(Item::Thread))
        .chain(sources.terminals.iter().cloned().map(Item::Terminal))
        .chain(sources.skills.iter().cloned().map(Item::Skill))
        .chain([Item::NewTerminal, Item::Documentation]);
    let mut found: Vec<_> = candidates
        .filter_map(|item| score(query, item.search_name()).map(|score| (score, item)))
        .collect();
    found.sort_by(|(a_score, a), (b_score, b)| {
        let (a, b) = (a.search_name(), b.search_name());
        (Reverse(*a_score), a.chars().count(), a).cmp(&(Reverse(*b_score), b.chars().count(), b))
    });
    found
        .into_iter()
        .take(MATCH_LIMIT)
        .map(|(_, item)| item)
        .collect()
}

fn entries(sources: Sources<'_>) -> impl Iterator<Item = Item> + '_ {
    sources.entries.iter().cloned().map(Item::Entry)
}

fn threads<'a>(query: &str, sources: Sources<'a>) -> impl Iterator<Item = Item> + 'a {
    ranked(query, sources.threads, |thread| thread.title.as_str())
        .into_iter()
        .map(|thread| Item::Thread(thread.clone()))
}

/// The thread's projects, under "New Terminal", and then its open terminals.
fn terminals(query: &str, sources: Sources<'_>) -> Vec<Item> {
    ranked(query, sources.projects, |project| project.label.as_str())
        .into_iter()
        .map(|project| Item::Project(project.clone()))
        .chain(
            ranked(query, sources.terminals, |terminal| terminal.label.as_str())
                .into_iter()
                .map(|terminal| Item::Terminal(terminal.clone())),
        )
        .collect()
}

/// The heading of the item's section in the picker: the commands' and the skills' in the slash
/// picker, and "New Terminal" and "Existing Terminals" in "Terminals"; none elsewhere.
pub fn section(token: &Token, item: &Item) -> Option<&'static str> {
    match (token.trigger, item) {
        (Trigger::Slash, _) => item.slash_section(),
        (Trigger::Mention, Item::Project(_) | Item::Terminal(_))
            if matches!(
                Category::of_query(&token.query),
                Some((Category::Terminals, _))
            ) =>
        {
            Some(if matches!(item, Item::Project(_)) {
                NEW_TERMINAL
            } else {
                EXISTING_TERMINALS
            })
        }
        (Trigger::Mention, _) => None,
    }
}

/// The choices whose names match the query by the fuzzy search of the files, best first; all of
/// them, in their order, for an empty query.
fn ranked<'a, T>(query: &str, choices: &'a [T], name: impl Fn(&T) -> &str) -> Vec<&'a T> {
    if query.is_empty() {
        return choices.iter().take(MATCH_LIMIT).collect();
    }
    let index = PathIndex::from_paths("", choices.iter().map(&name));
    let name = &name;
    index
        .search(query, MATCH_LIMIT)
        .into_iter()
        .flat_map(|found| {
            choices
                .iter()
                .filter(move |choice| name(choice) == found.path)
        })
        .take(MATCH_LIMIT)
        .collect()
}

/// The open picker: its token, the files the checkout gave for a query and the item chosen.
#[derive(Debug, Clone)]
pub struct Picker {
    pub token: Token,
    /// The files found and the query they were searched for.
    pub files: Vec<String>,
    pub files_query: Option<String>,
    pub selected: Option<Item>,
}

impl Picker {
    pub const fn new(token: Token) -> Self {
        Self {
            token,
            files: Vec::new(),
            files_query: None,
            selected: None,
        }
    }

    pub fn selected_index(&self, items: &[Item]) -> Option<usize> {
        match &self.selected {
            Some(selected) => items.iter().position(|item| item == selected),
            None => (!items.is_empty()).then_some(0),
        }
    }
}

#[cfg(test)]
#[path = "mention_picker_tests.rs"]
mod tests;
