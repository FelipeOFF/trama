//! The links of the transcript: a web page opens in the browser, a file of the checkout in a file
//! tab (#200), relative or as `worktree://<checkout>/<path>#L42` (L137).

use std::path::Path;

use editor::ToOffset as _;
use ui::prelude::*;

use super::{CheckoutFileOpened, ThreadView, markdown_sections};
use crate::file_tab::FileRef;
use crate::markdown::{checkout_link, is_web_link, link_at, worktree_link};
use crate::thread_store::Place;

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
        let place = self.store.read(cx).place();
        let opened = if let Some((checkout, link)) = worktree_link(target) {
            CheckoutFileOpened {
                file: place.map_or_else(
                    || FileRef::unattached(checkout.to_owned(), link.path.clone()),
                    |place| worktree_file(place, checkout, &link.path),
                ),
                row: link.row,
            }
        } else if let Some(place) = place
            && let Some(link) = checkout_link(&place.root, target)
        {
            CheckoutFileOpened {
                file: scoped_file(place, &place.root, &link.path, None),
                row: link.row,
            }
        } else {
            return;
        };
        cx.emit(opened);
    }
}

fn worktree_file(place: &Place, checkout: &str, path: &Path) -> FileRef {
    if checkout == place.checkout.to_string() {
        return scoped_file(place, &place.root, path, None);
    }
    if let Some(project) = place
        .attached
        .iter()
        .find(|project| checkout == project.checkout.to_string())
    {
        return scoped_file(place, &project.root, path, Some(&project.alias));
    }
    place
        .terminal_members
        .iter()
        .find(|member| checkout == member.checkout.to_string())
        .map_or_else(
            || FileRef::unattached(checkout.to_owned(), path.to_path_buf()),
            |member| FileRef::local(member.root.clone(), path.to_path_buf()),
        )
}

fn scoped_file(place: &Place, root: &Path, path: &Path, attachment: Option<&str>) -> FileRef {
    // Prefer the deepest alias of an attached virtual workspace.
    place
        .terminal_members
        .iter()
        .filter_map(|member| {
            let alias = Path::new(&member.alias);
            let alias = match attachment {
                Some(attachment) => alias.strip_prefix(attachment).ok()?,
                None => alias,
            };
            let relative = path.strip_prefix(alias).ok()?;
            Some((member, relative))
        })
        .max_by_key(|(member, _)| member.alias.len())
        .map_or_else(
            || FileRef::local(root.to_path_buf(), path.to_path_buf()),
            |(member, relative)| FileRef::local(member.root.clone(), relative.to_path_buf()),
        )
}
