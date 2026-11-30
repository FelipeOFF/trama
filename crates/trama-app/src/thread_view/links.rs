//! The links of the transcript: a web page opens in the browser, a file of the checkout in the
//! app (#137).

use editor::ToOffset as _;
use ui::prelude::*;

use super::{CheckoutFileOpened, ThreadView, markdown_sections};
use crate::markdown::{checkout_file_url, is_web_link, link_at};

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
        } else if let Some(place) = self.store.read(cx).place()
            && let Some(url) = checkout_file_url(&place.root, target)
        {
            cx.open_url(url.as_str());
            cx.emit(CheckoutFileOpened {
                root: place.root.clone(),
                url,
            });
        }
    }
}
