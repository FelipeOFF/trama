//! Captures the pinned section header and the count of active nested threads of the sidebar
//! (#218).

use std::path::Path;

use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, VisualTestAppContext,
    WindowHandle, point, px,
};
use trama_app::TramaWindow;
use trama_app::sidebar::{Row, active_descendants};
use trama_core::ThreadId;

use super::{Result, history, save, wait};

/// The History's screens, then a folded parent with threads running below it, then the list scrolled with the header of the
/// rows at the top pinned over it.
pub fn capture(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    history::capture(cx, window, out)?;
    let parent = window.update(cx, |window, _, cx| active_parent(window, cx))?;
    let parent = parent.ok_or("no thread has an active nested thread")?;
    let toggled = window.update(cx, |window, _, cx| {
        let sidebar = window.sidebar();
        let unfolded = sidebar
            .read(cx)
            .rows()
            .iter()
            .any(|row| matches!(row, Row::Thread { row, .. } if row.parent == Some(parent)));
        if unfolded {
            sidebar.update(cx, |sidebar, cx| sidebar.toggle_children(parent, cx));
        }
        unfolded
    })?;
    scroll(cx, window, 100_000.)?;
    save(cx, window, &out.join("sidebar-active-children.png"))?;
    scroll(cx, window, -250.)?;
    save(cx, window, &out.join("sidebar-sticky-header.png"))?;
    scroll(cx, window, 100_000.)?;
    if toggled {
        window.update(cx, |window, _, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| sidebar.toggle_children(parent, cx));
        })?;
    }
    Ok(())
}

/// The first thread of the list with an active thread below it.
fn active_parent(window: &TramaWindow, cx: &gpui::App) -> Option<ThreadId> {
    let sidebar = window.sidebar().read(cx);
    let shown = sidebar.settings().list.subthreads;
    sidebar.rows().into_iter().find_map(|row| match row {
        Row::Thread { row, .. } if active_descendants(sidebar.data(), shown, row.id) > 0 => {
            Some(row.id)
        }
        _ => None,
    })
}

/// Scrolls the list by `delta` pixels, positive towards its top, and draws it again.
fn scroll(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    delta: f32,
) -> Result<()> {
    cx.simulate_event(
        window.into(),
        ScrollEvent {
            position: point(px(130.), px(400.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        },
    );
    wait(cx, window, |_, _| true)
}
