//! Captures the History view of the sidebar (#217).

use std::path::Path;

use gpui::{VisualTestAppContext, WindowHandle};
use trama_app::TramaWindow;

use super::{Result, save, wait};

/// The History (#217), as the sidebar's clock opens it: the threads grouped by time with the two
/// filters on top, the menu of "Filter History by Project", "Show Archived Threads" on, and the
/// message of a project without threads, "No history for this project".
pub fn capture(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let empty = window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .projects
            .iter()
            .find(|project| project.threads.is_empty())
            .map(|project| project.id)
    })?;
    window.update(cx, |window, native, cx| {
        window.toggle_thread_history(native, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).history_open()
    })?;
    save(cx, window, &out.join("history.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_history_project_menu(native, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).history_project_menu_open()
    })?;
    save(cx, window, &out.join("history-project-menu.png"))?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.set_history_project(None, cx));
        window
            .sidebar()
            .update(cx, trama_app::Sidebar::toggle_history_archived_only);
    })?;
    wait(cx, window, |window, cx| {
        let sidebar = window.sidebar().read(cx);
        sidebar.settings().list.history_archived_only && !sidebar.history_project_menu_open()
    })?;
    save(cx, window, &out.join("history-archived.png"))?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_history_archived_only(cx);
            sidebar.set_history_project(empty, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        let sidebar = window.sidebar().read(cx);
        !sidebar.settings().list.history_archived_only
            && sidebar.settings().list.history_project == empty
    })?;
    save(cx, window, &out.join("history-empty-project.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_history_project(None, cx);
        });
        window.toggle_thread_history(native, cx);
    })?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).history_open()
    })
}
