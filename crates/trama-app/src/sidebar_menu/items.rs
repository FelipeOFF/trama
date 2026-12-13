//! Labels, groups and shortcuts for the thread menu.

use gpui::Action;
use trama_runtime::ChildKind;

use crate::sidebar_data::ThreadRow;

/// An item of the thread's context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Rename,
    RegenerateTitle,
    CopyOptions,
    Pin,
    Bookmark,
    Unread,
    AutoTag,
    MoreTags,
    ManageTags,
    ApplyTagsToSubthreads,
    Fork,
    Review,
    ViewDetails,
    ClearMergeIndicators,
    Archive,
    Unarchive,
    Delete,
    /// "Share", grayed until the account and server milestone (L137).
    Share,
    /// "Show Tag Names", the setting `thread_list.show_tag_names`.
    ShowTagNames,
}

/// The group of the tags in the thread's menu, under the "Tags" heading.
pub(super) const TAGS_GROUP: u8 = 5;

/// The debug selector of each item, in the order of [`MenuItem`].
const SELECTORS: [&str; 19] = [
    "thread-menu-rename",
    "thread-menu-regenerate-title",
    "thread-menu-copy-options",
    "thread-menu-pin",
    "thread-menu-bookmark",
    "thread-menu-unread",
    "thread-menu-auto-tag",
    "thread-menu-more-tags",
    "thread-menu-manage-tags",
    "thread-menu-apply-tags-to-subthreads",
    "sidebar-fork-thread",
    "sidebar-start-review",
    "thread-menu-view-details",
    "thread-menu-clear-merge-indicators",
    "thread-menu-archive",
    "thread-menu-unarchive",
    "thread-menu-delete",
    "thread-menu-share",
    "thread-menu-show-tag-names",
];

/// What "Copy Options" copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOption {
    Title,
    Content,
    Json,
}

impl CopyOption {
    pub(super) const ALL: [Self; 3] = [Self::Title, Self::Content, Self::Json];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Title => "Thread Title",
            Self::Content => "Thread Content",
            Self::Json => "Thread Content as JSON",
        }
    }

    pub(super) const fn selector(self) -> &'static str {
        match self {
            Self::Title => "thread-menu-copy-title",
            Self::Content => "thread-menu-copy-content",
            Self::Json => "thread-menu-copy-json",
        }
    }
}

impl MenuItem {
    /// The items of the thread's menu, in order, with their texts for the thread as it is now:
    /// "Pin" or "Unpin", "Bookmark" or "Remove Bookmark", "Mark as Unread" or "Mark as Read", and
    /// "Clear Merge Indicators" only when the thread has one.
    pub fn for_thread(row: &ThreadRow) -> Vec<(Self, &'static str)> {
        let mut items = vec![
            (Self::Share, "Share"),
            (Self::Fork, "Fork Thread"),
            (Self::Review, "Start Review"),
            (Self::Rename, "Rename"),
            (Self::RegenerateTitle, "Regenerate Title"),
            (Self::Pin, if row.marks.pinned { "Unpin" } else { "Pin" }),
            (
                Self::Bookmark,
                if row.marks.bookmarked {
                    "Remove Bookmark"
                } else {
                    "Bookmark"
                },
            ),
            (
                Self::Unread,
                if row.unread {
                    "Mark as Read"
                } else {
                    "Mark as Unread"
                },
            ),
            (Self::ViewDetails, "View Details"),
            (Self::CopyOptions, "Copy Options"),
            (Self::AutoTag, "Auto-tag Thread"),
            (Self::MoreTags, "More Tags…"),
            (Self::ShowTagNames, "Show Tag Names"),
        ];
        // As the reference's `can_start_review_or_land` (L48): not on a review, a merge thread or
        // a subagent's thread.
        if !matches!(row.kind, None | Some(ChildKind::Plain)) {
            items.retain(|(item, _)| *item != Self::Review);
        }
        // "An attached subagent cannot create a fork." (#169)
        if row.kind == Some(ChildKind::Subagent) {
            items.retain(|(item, _)| *item != Self::Fork);
        }
        if row.marks.merge.is_some() {
            items.push((Self::ClearMergeIndicators, "Clear Merge Indicators"));
        }
        items.push((Self::Archive, "Archive"));
        items.push((Self::Delete, "Delete"));
        items
    }

    /// The debug selector of the item, the same as its element id.
    pub const fn selector(self) -> &'static str {
        SELECTORS[self as usize]
    }

    /// The action of the item's shortcut, which its row shows on the right, as the reference's
    /// menu: ⇧⌘S, F2, ⌥⌘P, ⌘D, ⇧⌘U and ⌘W (#215).
    pub fn action(self) -> Option<Box<dyn Action>> {
        Some(match self {
            Self::Share => Box::new(crate::ShareThread),
            Self::Rename => Box::new(crate::RenameThread),
            Self::Pin => Box::new(crate::ToggleThreadPinned),
            Self::Bookmark => Box::new(crate::ToggleThreadBookmarked),
            Self::Unread => Box::new(crate::ToggleThreadUnread),
            Self::Archive => Box::new(crate::ArchiveThread),
            _ => return None,
        })
    }

    /// The group of the reference's menu the item is in, top to bottom.
    pub(super) const fn group(self) -> u8 {
        match self {
            Self::Share => 0,
            Self::Fork | Self::Review => 1,
            Self::Rename | Self::RegenerateTitle => 2,
            Self::Pin | Self::Bookmark | Self::Unread => 3,
            Self::ViewDetails | Self::CopyOptions => 4,
            Self::AutoTag
            | Self::MoreTags
            | Self::ManageTags
            | Self::ApplyTagsToSubthreads
            | Self::ShowTagNames => TAGS_GROUP,
            Self::ClearMergeIndicators | Self::Archive | Self::Unarchive | Self::Delete => 6,
        }
    }

    pub(super) const fn description(self) -> Option<&'static str> {
        match self {
            Self::Review => Some(crate::thread_view::START_REVIEW_DESCRIPTION),
            _ => None,
        }
    }
}
