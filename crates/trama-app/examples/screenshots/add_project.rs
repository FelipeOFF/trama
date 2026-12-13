//! Captures the Projects header menu and the clone modal.

use std::path::Path;
use std::sync::Arc;

use gpui::{VisualTestAppContext, WindowHandle};
use trama_app::{Host, TramaWindow};

use super::{Result, Seeded, save, wait};

/// "Add Project" in the header of Projects (#216), as print 7: the menu with the projects the
/// sidebar knows, taken off it here, "Open Git Project…" and "Clone Git Project…", its search with
/// a query, the modal of the clone, and the modal after a clone that failed, with "Copy Git
/// error".
fn capture_header(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    use trama_app::thread_list::GroupBy;
    let known = window.update(cx, |window, _, cx| {
        let sidebar = window.sidebar().read(cx);
        ["billing-api", "cortex-docs"]
            .iter()
            .filter_map(|name| {
                sidebar
                    .data()
                    .projects
                    .iter()
                    .find(|project| project.name == *name)
                    .map(|project| project.id)
            })
            .collect::<Vec<_>>()
    })?;
    if known.len() != 2 {
        return Err("the sample instance lacks the projects the menu offers".into());
    }
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(GroupBy::Project, cx);
            for project in &known {
                sidebar.remove_project(*project, cx);
            }
        });
    })?;
    // The menu lists what the sidebar knew when it was last drawn, so it opens after that.
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).rows().iter().all(
            |row| !matches!(row, trama_app::sidebar::Row::Project { id, .. } if known.contains(id)),
        )
    })?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_add_project_menu(native, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).add_project_menu_open()
    })?;
    save(cx, window, &out.join("add-project-header-menu.png"))?;
    cx.simulate_input(window.into(), "bill");
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("add-project-header-search.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_add_project_menu(native, cx);
            sidebar.open_clone_modal(native, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).clone_modal_open()
    })?;
    save(cx, window, &out.join("clone-project-modal.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_clone_address("https://example.invalid/acme/orders-api.git", native, cx);
            sidebar.start_clone(cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).clone_status() == Some(trama_app::sidebar::CLONE_FAILED)
    })?;
    save(cx, window, &out.join("clone-project-failed.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.cancel_clone(native, cx);
            sidebar.show_all_projects(cx);
        });
    })?;
    Ok(())
}

/// The screenshots of "Add Project to Thread" (#150): the menu of the bar's folder button, with
/// the other projects and "Open Git Project…", and the bar with the project attached.
pub fn capture(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
    dir: &Path,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    let docs = dir.join("Projects/cortex-docs");
    std::fs::create_dir_all(&docs)?;
    let billing = dir.join("Projects/billing-api");
    std::fs::create_dir_all(&billing)?;
    for project in [&billing, &docs] {
        let runtime = host.runtime().clone();
        let project = project.clone();
        tokio.block_on(host.spawn(async move { runtime.open_workspace(project).await }))??;
    }
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread
                && store
                    .place()
                    .is_some_and(|place| place.attachable.len() >= 2)
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_add_project_menu(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).add_project_menu_open())
    })?;
    save(cx, window, &out.join("add-project-menu.png"))?;
    // "Search projects…" with a query (#160).
    cx.simulate_input(window.into(), "bill");
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("add-project-search.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_add_project_menu(native, cx));
        }
    })?;
    let runtime = host.runtime().clone();
    tokio
        .block_on(host.spawn(async move { runtime.attach_project(thread, &docs, None).await }))??;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .store()
                .read(cx)
                .place()
                .is_some_and(|place| place.attached.len() == 1)
        })
    })?;
    save(cx, window, &out.join("attached-project.png"))?;
    capture_header(cx, window, out)
}
