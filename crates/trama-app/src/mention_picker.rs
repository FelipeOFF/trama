//! The pickers of the composer's prefixes (L40), as the reference's mention picker.
//!
//! `@` at the start of a line or after a space, up to the caret, opens the mentions: the files of
//! the thread's checkout, its terminals and the skills. A file goes into the draft as `@path`,
//! which the runtime turns into a link to the checkout's file when the message is sent, so the
//! agent gets it as a reference. A terminal's screen goes as an attachment, and "New Terminal"
//! opens one. `/` opens the commands and the skills, as the reference's slash picker: the last
//! word before the caret starts with `/` and has no other `/`. A command runs at once; a skill goes
//! to the start of the draft as `/name`, which the runtime expands when the message is sent.

use std::ops::Range;

use trama_runtime::{PathIndex, TerminalId};

/// The reference's titles of the picker's sections.
pub const FILES_SECTION: &str = "Files & Directories";
pub const TERMINALS_SECTION: &str = "Terminals";
pub const SKILLS_SECTION: &str = "Skills";
pub const COMMANDS_SECTION: &str = "Commands";
/// The reference's item that opens a new terminal.
pub const NEW_TERMINAL: &str = "New Terminal";
/// The reference's texts of a picker with nothing to show.
pub const NO_MATCHING_MENTIONS: &str = "No matching mentions";
pub const NO_MATCHING_SLASH_COMMANDS: &str = "No matching slash commands";

/// How many files of the checkout the mentions list.
pub const FILE_LIMIT: usize = 8;
/// How many skills or terminals a section lists.
const SECTION_LIMIT: usize = 8;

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
    let word = &draft[start..end];
    let query = draft[start + 1.min(word.len())..caret].to_owned();
    let trigger = match word.chars().next()? {
        '@' => Trigger::Mention,
        '/' if !word[1..].contains('/') => Trigger::Slash,
        _ => return None,
    };
    Some(Token {
        trigger,
        range: start..end,
        query,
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
}

impl Command {
    pub const ALL: [Self; 3] = [Self::Fork, Self::Review, Self::Archive];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Fork => "fork",
            Self::Review => "review",
            Self::Archive => "archive",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fork => "Create an isolated fork with this thread's history",
            Self::Review => "Start a review of this thread",
            Self::Archive => "Archive the current thread",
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

/// An item of a picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    File(String),
    NewTerminal,
    Terminal(TerminalChoice),
    Skill(SkillChoice),
    Command(Command),
}

impl Item {
    /// The title of the item's section.
    pub const fn section(&self) -> &'static str {
        match self {
            Self::File(_) => FILES_SECTION,
            Self::NewTerminal | Self::Terminal(_) => TERMINALS_SECTION,
            Self::Skill(_) => SKILLS_SECTION,
            Self::Command(_) => COMMANDS_SECTION,
        }
    }

    /// The text of the item's row.
    pub fn label(&self) -> String {
        match self {
            Self::File(path) => path.clone(),
            Self::NewTerminal => NEW_TERMINAL.to_owned(),
            Self::Terminal(terminal) => terminal.label.clone(),
            Self::Skill(skill) => format!("/{}", skill.name),
            Self::Command(command) => format!("/{}", command.name()),
        }
    }

    /// The muted text after the label.
    pub const fn detail(&self) -> Option<&str> {
        match self {
            Self::Skill(skill) => Some(skill.description.as_str()),
            Self::Command(command) => Some(command.description()),
            _ => None,
        }
    }
}

/// What a picker lists for the token, best first in each section: the files found for the query,
/// the terminals and the skills, or the commands and the skills.
pub fn items(
    token: &Token,
    files: &[String],
    terminals: &[TerminalChoice],
    skills: &[SkillChoice],
) -> Vec<Item> {
    let query = token.query.as_str();
    let skills = ranked(query, skills, |skill| skill.name.as_str())
        .into_iter()
        .map(|skill| Item::Skill(skill.clone()));
    match token.trigger {
        Trigger::Mention => {
            let mut found: Vec<Item> = files.iter().cloned().map(Item::File).collect();
            if ranked(query, &[NEW_TERMINAL], |name| name).len() == 1 {
                found.push(Item::NewTerminal);
            }
            found.extend(
                ranked(query, terminals, |terminal| terminal.label.as_str())
                    .into_iter()
                    .map(|terminal| Item::Terminal(terminal.clone())),
            );
            found.extend(skills);
            found
        }
        Trigger::Slash => {
            let mut found: Vec<Item> = ranked(query, &Command::ALL, |command| command.name())
                .into_iter()
                .map(|command| Item::Command(*command))
                .collect();
            found.extend(skills);
            found
        }
    }
}

/// The choices whose names match the query by the fuzzy search of the files, best first; all of
/// them, in their order, for an empty query.
fn ranked<'a, T>(query: &str, choices: &'a [T], name: impl Fn(&T) -> &str) -> Vec<&'a T> {
    if query.is_empty() {
        return choices.iter().take(SECTION_LIMIT).collect();
    }
    let index = PathIndex::from_paths("", choices.iter().map(&name));
    index
        .search(query, SECTION_LIMIT)
        .into_iter()
        .filter_map(|found| choices.iter().find(|choice| name(choice) == found.path))
        .collect()
}

/// The open picker: its token, the files the checkout gave for a query and the item chosen.
#[derive(Debug, Clone)]
pub struct Picker {
    pub token: Token,
    /// The files found and the query they were searched for.
    pub files: Vec<String>,
    pub files_query: Option<String>,
    /// The query whose files the runtime is searching.
    pub searching: Option<String>,
    pub selected: usize,
}

impl Picker {
    pub const fn new(token: Token) -> Self {
        Self {
            token,
            files: Vec::new(),
            files_query: None,
            searching: None,
            selected: 0,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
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
}
