use std::sync::Arc;

use gpui::Context;
use trama_core::{ThreadId, ThreadStatus, WorkspaceId};

use super::TramaWindow;
use crate::sidebar::Sidebar;

impl TramaWindow {
    pub(super) fn open_project(&self, cx: &mut Context<Self>) {
        self.sidebar
            .update(cx, |_, cx| Sidebar::open_project_shortcut(cx));
    }

    // The center's button (#214) registers the folder so the empty window can list its project.
    pub(super) fn add_project_from_empty_state(&self, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        let host = Arc::clone(&self.host);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let runtime = host.runtime().clone();
            let opened = host.spawn(async move { runtime.open_workspace(dir).await });
            match opened.await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => tracing::warn!(%error, "the project could not be added"),
                Err(error) => tracing::warn!(%error, "adding the project stopped"),
            }
            this.update(cx, |this, cx| this.sidebar.update(cx, Sidebar::reload))
                .ok();
        })
        .detach();
    }

    /// The shortcut may reopen a conversation. Add Project looks for an unused composer.
    pub(super) fn open_thread_for_project(
        &self,
        project: WorkspaceId,
        empty_only: bool,
        cx: &Context<Self>,
    ) {
        let runtime = self.host.runtime().clone();
        let listed = self
            .host
            .spawn(async move { runtime.threads(project).await });
        cx.spawn(async move |this, cx| {
            let threads = match listed.await {
                Ok(Ok(threads)) => threads,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the project's threads could not be listed");
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "listing the project's threads stopped");
                    return;
                }
            };
            this.update(cx, |this, cx| {
                let existing = threads.iter().find(|row| {
                    row.parent.is_none()
                        && (!empty_only
                            || (row.thread.last_prompted_at.is_none()
                                && row.status == ThreadStatus::Idle
                                && !this.has_project_thread_draft(row.thread.id, cx)))
                });
                this.sidebar.update(cx, |sidebar, cx| {
                    if let Some(row) = existing {
                        sidebar.open_when_listed(row.thread.id, cx);
                    } else {
                        sidebar.new_thread_in(project, cx);
                    }
                });
            })
            .ok();
        })
        .detach();
    }

    fn has_project_thread_draft(&self, thread: ThreadId, cx: &gpui::App) -> bool {
        self.drafts
            .get(&thread)
            .is_some_and(|draft| !draft.text.trim().is_empty())
            || self.stores.get(&thread).is_some_and(|store| {
                !store
                    .read(cx)
                    .draft_buffer()
                    .read(cx)
                    .text()
                    .trim()
                    .is_empty()
            })
    }
}
