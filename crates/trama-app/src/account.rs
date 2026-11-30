//! Who uses the app (L14). The account comes with the account and server milestone; until then
//! the app runs without one, as the local person from `git config`.

use std::path::Path;
use std::process::Command;

use ui::prelude::*;

use crate::style::{self, color};

/// The name shown when `git config` has none.
pub const FALLBACK_NAME: &str = "Local User";
/// The note on the disabled "Sign In" while there is no account.
pub const SIGN_IN_NOTE: &str = "Available with Trama VIP";

/// The person using the app and what their account allows.
pub trait AccountProvider: std::fmt::Debug {
    /// The name shown in the sidebar footer.
    fn display_name(&self) -> String;

    /// The `@handle` of the account, below the name in the account menu. Without an account,
    /// there is none.
    fn handle(&self) -> Option<String>;

    /// Whether the person can sign in. Without an account server, nobody can.
    fn can_sign_in(&self) -> bool;

    /// Why "Sign In" is disabled, when it is.
    fn sign_in_note(&self) -> Option<String>;

    /// The organization of the account. Without one, the organization switcher, Share and
    /// Overview stay hidden.
    fn organization(&self) -> Option<String>;
}

/// The person's initials, from the first letters of the first and last words of the name.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = |word: &&str| word.chars().next();
    let letters: String = match words.as_slice() {
        [] => String::new(),
        [only] => first(only).into_iter().collect(),
        [head, .., last] => first(head).into_iter().chain(first(last)).collect(),
    };
    letters.to_uppercase()
}

/// The local account's initials, as shown in the sidebar and message metadata.
pub(crate) fn initials_avatar(name: &str, selector: &'static str) -> Div {
    let letters = initials(name);
    let debug = format!("{selector}-{letters}");
    div()
        .debug_selector(move || debug)
        .size(px(18.))
        .flex_none()
        .rounded_full()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(8.))
        .text_color(color(style::TEXT_MUTED))
        .child(letters)
}

/// The app without an account: the local person, named by `git config user.name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAccount {
    name: String,
}

impl LocalAccount {
    /// The local person with this name.
    pub fn named(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    /// The local person as `git config user.name` gives it in the directory: the repository's
    /// configuration, then the person's and the system's. Without git or a name, the fallback.
    pub fn from_git_config(dir: &Path) -> Self {
        let name = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["config", "--get", "user.name"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        Self::named(name.unwrap_or_else(|| FALLBACK_NAME.to_owned()))
    }
}

impl AccountProvider for LocalAccount {
    fn display_name(&self) -> String {
        self.name.clone()
    }

    fn handle(&self) -> Option<String> {
        None
    }

    fn can_sign_in(&self) -> bool {
        false
    }

    fn sign_in_note(&self) -> Option<String> {
        Some(SIGN_IN_NOTE.to_owned())
    }

    fn organization(&self) -> Option<String> {
        None
    }
}
