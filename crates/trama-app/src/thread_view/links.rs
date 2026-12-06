//! The links of the transcript: a web page opens in the browser, a file of the checkout in a file
//! tab (#200), relative or as `worktree://<checkout>/<path>#L42` (L137).

use editor::ToOffset as _;
use ui::prelude::*;

use super::{CheckoutFileOpened, ThreadView, markdown_sections};
use crate::markdown::{checkout_link, is_web_link, link_at, worktree_link};

impl ThreadView {
    pub(super) fn open_link(&self, cx: &mut Context<Self>) {
        if !self.open_link_at_caret(cx) {
            cx.propagate();
        }
    }

    pub(super) fn open_link_at_caret(&self, cx: &mut Context<Self>) -> bool {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let caret = editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let text = snapshot.text();
        let draft_start = text.len() - self.parts.draft_len(cx);
        let target = markdown_sections(&self.shown(cx), draft_start..text.len())
            .into_iter()
            .find(|section| section.contains(&caret))
            .and_then(|section| {
                let offset = caret - section.start;
                link_at(&text[section], offset)
            });
        target.is_some_and(|target| {
            self.open_link_target(target, cx);
            true
        })
    }

    pub(super) fn open_link_target(&self, target: &str, cx: &mut Context<Self>) {
        if is_web_link(target) {
            cx.open_url(target);
            return;
        }
        let Some(place) = self.store.read(cx).place() else {
            return;
        };
        let root = place.root.clone();
        let opened = if let Some((checkout, link)) = worktree_link(target) {
            let other = checkout != place.checkout.to_string();
            CheckoutFileOpened {
                root,
                path: link.path,
                row: link.row,
                unavailable: other.then_some(crate::file_tab::NO_ATTACHED_WORKTREE),
            }
        } else if let Some(link) = checkout_link(&root, target) {
            CheckoutFileOpened {
                root,
                path: link.path,
                row: link.row,
                unavailable: None,
            }
        } else {
            return;
        };
        cx.emit(opened);
    }
}
