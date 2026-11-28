//! The tags of the instance (#145, L27): a label with a name and one of eight colors that the
//! person, or the model when asked, applies to threads. A thread can have several.

use serde::{Deserialize, Serialize};

use crate::TagId;

/// The color of a tag, one of the eight of the reference, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagColor {
    Orange,
    Pink,
    Lime,
    Purple,
    Amber,
    Red,
    Blue,
    Gray,
}

impl TagColor {
    pub const ALL: [Self; 8] = [
        Self::Orange,
        Self::Pink,
        Self::Lime,
        Self::Purple,
        Self::Amber,
        Self::Red,
        Self::Blue,
        Self::Gray,
    ];

    /// The name the database keeps.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Orange => "orange",
            Self::Pink => "pink",
            Self::Lime => "lime",
            Self::Purple => "purple",
            Self::Amber => "amber",
            Self::Red => "red",
            Self::Blue => "blue",
            Self::Gray => "gray",
        }
    }

    /// The name the person reads, as the reference.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Orange => "Orange",
            Self::Pink => "Pink",
            Self::Lime => "Lime",
            Self::Purple => "Purple",
            Self::Amber => "Amber",
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Gray => "Gray",
        }
    }

    /// The color of the name the database keeps, or of its label, in any case.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|color| color.as_str().eq_ignore_ascii_case(name.trim()))
    }
}

/// A tag of the instance.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Tag {
    pub id: TagId,
    pub name: String,
    pub color: TagColor,
}

/// Normalizes a tag name for catalog uniqueness and matching model replies.
pub fn tag_name_key(name: &str) -> String {
    name.trim().chars().flat_map(char::to_lowercase).collect()
}

#[cfg(test)]
#[path = "tag_tests.rs"]
mod tests;
