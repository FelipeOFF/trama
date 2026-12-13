//! Subthread tabs belong to the panel that opened them, even when another thread is primary.

use std::collections::{HashMap, HashSet};

use gpui::{App, AppContext as _, Context, Entity, Focusable as _, SharedString, Window};
use trama_core::{MutationVersion, ThreadId};
use trama_runtime::ChildKind;

use super::TramaWindow;
use crate::file_pane::FilePane;
use crate::sidebar_data::ThreadRow;
use crate::subthread_tab::SubthreadTab;
use crate::thread_store::{OpenSubthread, ThreadStore};
use crate::thread_view::ThreadView;

/// What the window knows of the subthreads in tabs (#210).
pub(super) struct SubthreadTabs {
    /// The native window, where a subthread a store asks to open in a tab opens.
    pub(super) window: gpui::AnyWindowHandle,
    /// The change count of each subthread in a tab the last time the sidebar read it, to read its
    /// transcript again when another process changes it.
    seen: HashMap<ThreadId, (MutationVersion, bool)>,
}

impl SubthreadTabs {
    pub(super) fn new(window: &Window) -> Self {
        Self {
            window: window.window_handle(),
            seen: HashMap::new(),
        }
    }
}

impl TramaWindow {
    /// Opens the subthread in a tab of the open thread's file pane (#210, L150), or activates the
    /// tab that has it: its whole view, with its transcript and composer, which follows its turns.
    pub(super) fn open_subthread_tab(
        &mut self,
        thread: ThreadId,
        subthread: OpenSubthread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pending) = self.file_pane_restores.get_mut(&thread) {
            pending.subthreads.push(subthread);
            return;
        }
        let child = subthread.thread;
        let pane = self.open_file_pane(thread, window, cx);
        let store = self.thread_store_with_parent(child, subthread.attached_parent, cx);
        let settings = self.host.runtime().instance().settings();
        let (person, mention_users) = (self.person.clone(), self.mention_users);
        let focus = self
            .thread
            .as_ref()
            .is_some_and(|open| open.row.id == thread);
        let row = self.sidebar.read(cx).data().any_thread(child).cloned();
        let title: SharedString = row
            .as_ref()
            .map_or(crate::transcript::UNTITLED_SUBAGENT, |row| {
                row.title.as_str()
            })
            .to_owned()
            .into();
        let tab = pane.update(cx, |pane, cx| {
            pane.reveal();
            pane.open_subthread(
                child,
                |window, cx| {
                    let view = cx.new(|cx| {
                        let mut view = ThreadView::new_unfocused(store, settings, window, cx);
                        view.set_person(person);
                        view.set_mention_users(mention_users);
                        view
                    });
                    cx.new(|cx| SubthreadTab::new(child, view, title, cx))
                },
                focus,
                window,
                cx,
            )
        });
        if let Some(row) = &row {
            tab.update(cx, |tab, cx| tab.follow_row(row, cx));
            self.subthread_tabs.seen.entry(child).or_insert_with(|| {
                let archived = self.sidebar.read(cx).data().thread(child).is_none();
                (row.mutation_version, archived)
            });
        }
        if focus {
            self.reveal_file_pane(window, cx);
        }
        cx.notify();
    }

    /// "Back to Parent Thread" in a subthread's tab, as the reference's: a parent that is itself a
    /// subagent opens in a tab, another one as the primary thread, which takes the focus.
    pub(super) fn open_parent(
        &mut self,
        parent: ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let primary = self.thread.as_ref().map(|open| open.row.id);
        let subagent = self
            .sidebar
            .read(cx)
            .data()
            .any_thread(parent)
            .is_some_and(|row| row.kind.is_some_and(ChildKind::is_subagent));
        if primary == Some(parent) {
            if let Some(view) = self.thread_view() {
                let focus = view.read(cx).editor().focus_handle(cx);
                window.focus(&focus, cx);
            }
        } else if let Some(primary) = primary.filter(|_| subagent) {
            let subthread = OpenSubthread {
                thread: parent,
                attached_parent: None,
            };
            self.open_subthread_tab(primary, subthread, window, cx);
        } else {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.open_linked_thread(parent, cx));
        }
    }

    /// Whether the window shows the thread: as the main one, or in a tab of its file pane.
    pub(super) fn shows_thread(&self, thread: ThreadId, cx: &App) -> bool {
        self.thread.as_ref().is_some_and(|open| {
            open.row.id == thread
                || self.file_panes.get(&open.row.id).is_some_and(|(pane, _)| {
                    pane.read(cx)
                        .subthread_tabs()
                        .any(|tab| tab.read(cx).thread() == thread)
                })
        })
    }

    /// The subthreads in a tab of any file pane, whose stores the window keeps.
    fn subthreads_in_tabs(&self, cx: &App) -> HashSet<ThreadId> {
        self.file_panes
            .values()
            .flat_map(|(pane, _)| pane.read(cx).subthread_tabs())
            .map(|tab| tab.read(cx).thread())
            .collect()
    }

    /// Follows the sidebar's snapshot, including panels kept for another primary thread.
    pub(super) fn refresh_subthread_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut open = HashMap::<_, Vec<_>>::new();
        for (pane, _) in self.file_panes.values() {
            for tab in pane.read(cx).subthread_tabs() {
                open.entry(tab.read(cx).thread())
                    .or_default()
                    .push((pane.clone(), tab.clone()));
            }
        }
        self.subthread_tabs
            .seen
            .retain(|child, _| open.contains_key(child));
        for (child, tabs) in open {
            let data = self.sidebar.read(cx).data();
            let row = data.any_thread(child).cloned();
            let archived = data.thread(child).is_none();
            let seen = self.subthread_tabs.seen.get(&child).copied();
            // A card can open before the sidebar first lists its child.
            let closed =
                seen.is_some_and(|(_, was_archived)| row.is_none() || (archived && !was_archived));
            if closed {
                self.subthread_tabs.seen.remove(&child);
                for (pane, _) in tabs {
                    pane.update(cx, |pane, cx| pane.close_subthread(child, window, cx));
                }
            } else if let Some(row) = row {
                self.follow_subthread_row(&row, archived, &tabs, cx);
            }
        }
    }

    fn follow_subthread_row(
        &mut self,
        row: &ThreadRow,
        archived: bool,
        tabs: &[(Entity<FilePane>, Entity<SubthreadTab>)],
        cx: &mut Context<Self>,
    ) {
        for (_, tab) in tabs {
            tab.update(cx, |tab, cx| tab.follow_row(row, cx));
        }
        let seen = self
            .subthread_tabs
            .seen
            .insert(row.id, (row.mutation_version, archived));
        if seen.is_some_and(|(version, _)| version != row.mutation_version)
            && let Some(store) = self.stores.get(&row.id)
            && !store.read(cx).is_running()
        {
            store.update(cx, ThreadStore::reload);
        }
    }

    pub(super) fn prune_thread_stores(&mut self, primary: Option<ThreadId>, cx: &App) {
        let in_tabs = self.subthreads_in_tabs(cx);
        self.subthread_tabs
            .seen
            .retain(|id, _| in_tabs.contains(id));
        self.stores.retain(|id, store| {
            let store = store.read(cx);
            if Some(*id) == primary
                || in_tabs.contains(id)
                || store.is_busy()
                || store.comment_draft_is_busy()
                || store.terminals().read(cx).is_active(cx)
            {
                return true;
            }
            let draft = store.draft(store.draft_buffer().read(cx).text());
            if !draft.is_empty() {
                self.drafts.insert(*id, draft);
            }
            false
        });
        self.store_events
            .retain(|id, _| self.stores.contains_key(id));
    }
}
