//! Comments on a file or on the review diff (#208, L138), as the reference's: they join the same
//! stack of comments not sent as the transcript's (#196), with the same keys, go to the agent with
//! the next message and keep their chain with the agent's replies. Their cards show in the file
//! tab or the diff tab that has their file, which ask the view for them.

use std::path::PathBuf;

use gpui::Entity;
use trama_core::{CommentEntry, CommentGroup, CommentId, FileExcerpt, MessageId};
use ui::prelude::*;

use super::ThreadView;
use super::comments::{CommentCard, card_id};
use crate::file_tab::FileRef;

/// The card of a comment on a file or the diff, with its excerpt.
#[derive(Debug, Clone)]
pub struct FileCommentCard {
    pub id: Option<CommentId>,
    pub excerpt: FileExcerpt,
    pub card: CommentCard,
    /// Whether the comment is being written, not delivered.
    pub pending: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FileCommentLayout {
    id: String,
    row: u32,
    rows: u32,
    width: Pixels,
    hidden: bool,
    chain: Vec<CommentEntry>,
}

impl FileCommentCard {
    /// What tells one layout of the cards from another: the card, its place and its size when
    /// it is `width` wide.
    pub fn signature(&self, width: Pixels, cx: &App) -> FileCommentLayout {
        FileCommentLayout {
            id: self.card.id().to_owned(),
            row: self.excerpt.end.line,
            rows: self.card.rows_within(width, cx),
            width,
            hidden: self.card.hidden,
            chain: self.card.chain.clone(),
        }
    }
}

impl ThreadView {
    /// Opens a comment on an excerpt of a file or of the diff, with `typed` written, as ⌥⌘M or
    /// typing in the comment mode do; a comment on the same excerpt not sent yet takes the text.
    pub fn comment_on_file(
        &mut self,
        excerpt: FileExcerpt,
        quote: String,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() {
            return;
        }
        let same = self
            .pending
            .list
            .iter()
            .find(|pending| {
                pending.group.file.as_ref().is_some_and(|known| {
                    known.root == excerpt.root
                        && known.path == excerpt.path
                        && known.diff == excerpt.diff
                        && known.start == excerpt.start
                        && known.end == excerpt.end
                })
            })
            .map(|pending| pending.key.clone());
        if let Some(key) = same {
            self.focus_comment(&key, window, cx);
            if let Some(pending) = self.pending_comment(&key)
                && !typed.is_empty()
            {
                pending
                    .editor
                    .update(cx, |editor, cx| editor.insert(typed, window, cx));
            }
            return;
        }
        let group = CommentGroup {
            id: Some(CommentId::new()),
            // A comment on a file names no message (`file` holds its excerpt).
            message: MessageId::new(),
            offset: 0,
            before: String::new(),
            quote,
            after: String::new(),
            comments: Vec::new(),
            file: Some(excerpt),
        };
        self.start_comment(group, typed, true, window, cx);
        if let Some(key) = self.pending.active.clone() {
            self.keep_comment_draft(&key, cx);
        }
        self.refresh_comments(window, cx);
    }

    /// Opens the file of a comment's excerpt at its first line, as a click on its item does.
    pub(super) fn reveal_file_excerpt(excerpt: &FileExcerpt, cx: &mut Context<Self>) {
        cx.emit(super::CheckoutFileOpened {
            file: FileRef::local(PathBuf::from(&excerpt.root), PathBuf::from(&excerpt.path)),
            row: Some(excerpt.start.line.saturating_sub(1)),
        });
    }
}

/// The cards of the comments on files and on the diff: the ones being written and the delivered
/// ones, with the agent's replies, that no comment being written continues.
pub fn file_comment_cards(view: &Entity<ThreadView>, cx: &App) -> Vec<FileCommentCard> {
    let this = view.read(cx);
    if this.editing.is_some() {
        return Vec::new();
    }
    let weak = view.downgrade();
    let mut cards: Vec<FileCommentCard> = this
        .store
        .read(cx)
        .comment_threads()
        .iter()
        .filter(|thread| {
            !this
                .pending
                .list
                .iter()
                .any(|pending| thread.group.same_chain(&pending.group))
        })
        .filter_map(|thread| {
            let excerpt = thread.group.file.clone()?;
            let id = card_id(thread);
            let hidden = this.delivered_comments.hidden.contains(&id);
            Some(FileCommentCard {
                id: thread.group.id,
                excerpt,
                card: CommentCard {
                    id,
                    chain: thread.chain(),
                    editor: None,
                    hidden,
                    note: false,
                    view: weak.clone(),
                },
                pending: false,
            })
        })
        .collect();
    for pending in this.ordered_pending() {
        let Some(excerpt) = pending.group.file.clone() else {
            continue;
        };
        cards.push(FileCommentCard {
            id: pending.group.id,
            excerpt,
            card: CommentCard {
                id: pending.key.clone(),
                chain: pending.group.comments.clone(),
                editor: Some(pending.editor.clone()),
                hidden: false,
                note: false,
                view: weak.clone(),
            },
            pending: true,
        });
    }
    cards
}
