//! The order the person dragged the projects into (B8 of #164, `thread_list.project_order`), as
//! the reference's `project_order` and `ThreadList::move_project`.

use trama_core::WorkspaceId;

/// Puts the items in the dragged order. The ones outside it, such as a project opened later, come
/// first, in the order they already had, as the reference sorts them.
pub fn order_projects<T>(items: &mut [T], order: &[WorkspaceId], id: impl Fn(&T) -> WorkspaceId) {
    items.sort_by_key(|item| {
        let id = id(item);
        order.iter().position(|ordered| *ordered == id)
    });
}

/// The order after the person drops `dragged` at `slot` of the `shown` projects: before the first
/// project shown from there on, or after the last one shown above it. `all` has every project in
/// its current order, so the ones not shown keep their places relative to the other projects.
/// Returns `None` if the visible order is unchanged or there is no anchor.
pub fn move_project(
    all: &[WorkspaceId],
    shown: &[WorkspaceId],
    dragged: WorkspaceId,
    slot: usize,
) -> Option<Vec<WorkspaceId>> {
    let mut order: Vec<_> = all.iter().copied().filter(|id| *id != dragged).collect();
    let slot = slot.min(shown.len());
    let other = |id: &&WorkspaceId| **id != dragged;
    let place = |id: &WorkspaceId| order.iter().position(|ordered| ordered == id);
    let at = match shown[slot..].iter().find(other) {
        Some(below) => place(below)?,
        None => place(shown[..slot].iter().rev().find(other)?)? + 1,
    };
    order.insert(at, dragged);
    let was = all.iter().filter(|id| shown.contains(id));
    let now = order.iter().filter(|id| shown.contains(id));
    (!was.eq(now)).then_some(order)
}
