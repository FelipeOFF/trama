//! Dragging the projects to order them (B8 of #164), as the reference's `DraggedProject` and
//! `drop_slot_at`: the slot is above the block of a project, over the upper half of its row, or
//! below the block, anywhere else over it, with a line that shows it. The order is kept in
//! `thread_list.project_order`.

use gpui::DragMoveEvent;
use trama_core::WorkspaceId;
use ui::prelude::*;

use super::{Row, Sidebar};
use crate::style::{self, color};
use crate::thread_list::{move_project, order_projects};

/// The height of the line that shows where the project lands.
const LINE_HEIGHT: f32 = 2.;

/// A project the person drags to another place in "Projects".
#[derive(Debug, Clone)]
pub struct DraggedProject {
    pub project: WorkspaceId,
    pub name: String,
}

impl Render for DraggedProject {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(Label::new(self.name.clone()))
    }
}

/// Where the dragged project would land.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DropSlot {
    /// Its index among the projects shown.
    index: usize,
    /// How far below the top of the list the line goes.
    line: Pixels,
}

/// The slot under `y`, both measured from the top of the list, given the span of each row.
fn drop_slot(
    rows: &[Row],
    y: Pixels,
    span: impl Fn(usize) -> Option<(Pixels, Pixels)>,
) -> Option<DropSlot> {
    let hovered = (0..rows.len())
        .find(|row| span(*row).is_some_and(|(top, bottom)| top <= y && y < bottom))?;
    let is_header = |row: &Row| matches!(row, Row::Project { .. } | Row::Section { .. });
    let header = rows[..=hovered].iter().rposition(is_header)?;
    if !matches!(rows[header], Row::Project { .. }) {
        return None;
    }
    let index = rows[..header]
        .iter()
        .filter(|row| matches!(row, Row::Project { .. }))
        .count();
    let (top, bottom) = span(header)?;
    if hovered == header && y < (top + bottom) * 0.5 {
        return Some(DropSlot { index, line: top });
    }
    let end = rows[header + 1..]
        .iter()
        .position(is_header)
        .map_or(rows.len(), |next| header + 1 + next);
    Some(DropSlot {
        index: index + 1,
        line: span(end - 1)?.1,
    })
}

impl Sidebar {
    /// Follows the dragged project over the list.
    pub(super) fn hover_project_drop(
        &mut self,
        event: &DragMoveEvent<DraggedProject>,
        cx: &mut Context<Self>,
    ) {
        let position = event.event.position;
        let slot = event
            .bounds
            .contains(&position)
            .then(|| {
                let y = position.y - event.bounds.top();
                let rows = self.rows();
                // What the pinned header covers takes no drop.
                if y < px(super::ROW_HEIGHT) && self.pinned(&rows).is_some() {
                    return None;
                }
                drop_slot(&rows, y, |row| self.row_span(row))
            })
            .flatten();
        if self.project_drop != slot {
            self.project_drop = slot;
            cx.notify();
        }
    }

    /// Moves the project to the slot under the pointer and keeps the order.
    pub(super) fn drop_project(&mut self, dragged: &DraggedProject, cx: &mut Context<Self>) {
        let Some(slot) = self.project_drop.take() else {
            return;
        };
        cx.notify();
        let shown: Vec<_> = self
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::Project { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let mut all: Vec<_> = self
            .data
            .projects
            .iter()
            .map(|project| project.id)
            .collect();
        order_projects(&mut all, &self.settings.list.project_order, |id| *id);
        if let Some(order) = move_project(&all, &shown, dragged.project, slot.index) {
            self.settings.set_project_order(order);
        }
    }

    /// The line at the slot, while a project is dragged over one.
    pub(super) fn render_drop_line(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let slot = self.project_drop.filter(|_| cx.has_active_drag())?;
        Some(
            div()
                .debug_selector(|| "project-drop-line".to_owned())
                .absolute()
                .left_0()
                .right_0()
                .top(slot.line - px(LINE_HEIGHT / 2.))
                .h(px(LINE_HEIGHT))
                .bg(color(style::ACCENT)),
        )
    }
}
