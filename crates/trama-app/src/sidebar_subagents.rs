//! The row of a subagent below its parent (#169), as the reference's
//! `render_attached_subagent_item`: the robot before the title, the queued one while it waits,
//! the line that guides the group down from the parent's chevron, and the status, "Queued" or
//! stopped before it returned. Its menu is the reference's `attached-subagent-context-menu`.

use trama_core::ThreadStatus;
use trama_runtime::{ChildKind, Progress};
use ui::prelude::*;

use crate::sidebar_data::ThreadRow;
use crate::style::{self, color};
use crate::thread_view::subagent_icon;

/// The status of a subagent that has not started, as the reference.
pub const QUEUED: &str = "Queued";
/// Why a subagent stopped before it returned, as the reference's failure of the row.
pub const STOPPED_BEFORE_RESULT: &str = "The delegated task was stopped before it returned a \
    result. Open the subthread to review its progress.";

/// How far left of the title the guide runs: under the middle of the parent's chevron.
const GUIDE_OFFSET: f32 = 28.;

/// Whether the row is a subagent's, of the external agent or a native one (#184).
pub(super) fn is_subagent(row: &ThreadRow) -> bool {
    row.kind.is_some_and(ChildKind::is_subagent)
}

/// What a subagent's row shows before its title: the guide down from a parent it sits below, and
/// the robot.
pub(super) fn lead(row: &ThreadRow, indent: f32) -> Vec<AnyElement> {
    let mut lead = Vec::new();
    if row.depth > 0 {
        lead.push(guide(row, indent));
    }
    lead.push(icon(row));
    lead
}

/// What the row says at its end: a subagent's own status, unless its turn waits for someone.
pub(super) fn indicator(
    row: &ThreadRow,
    subagent: bool,
    otherwise: Option<AnyElement>,
) -> Option<AnyElement> {
    if subagent && row.waiting_on.is_none() {
        status(row).or(otherwise)
    } else {
        otherwise
    }
}

/// The vertical line left of the group of subagents, one row high: the rows of a group draw one
/// line down from their parent.
fn guide(row: &ThreadRow, indent: f32) -> AnyElement {
    let id = row.id;
    div()
        .debug_selector(move || format!("subagent-guide-{id}"))
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(indent - GUIDE_OFFSET))
        .w(px(1.))
        .bg(color(style::BORDER_VARIANT))
        .into_any_element()
}

/// The robot before the title, the queued one while the subagent has not started.
fn icon(row: &ThreadRow) -> AnyElement {
    let id = row.id;
    let queued = row.progress == Progress::Queued;
    div()
        .debug_selector(move || format!("attached-subagent-{id}"))
        .flex_none()
        .child(
            div()
                .when(queued, |this| {
                    this.debug_selector(move || format!("subagent-icon-queued-{id}"))
                })
                .child(
                    subagent_icon(queued)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                ),
        )
        .into_any_element()
}

/// The status at the end of the row: "Queued" before it starts, and the stop or the failure
/// before it returned, with the reference's reason on hover.
fn status(row: &ThreadRow) -> Option<AnyElement> {
    let id = row.id;
    match row.progress {
        Progress::Queued => Some(
            div()
                .debug_selector(move || format!("subagent-status-queued-{id}"))
                .flex_none()
                .child(
                    Label::new(QUEUED)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .into_any_element(),
        ),
        Progress::Stopped => Some(
            div()
                .id(SharedString::from(format!("subagent-stopped-{id}")))
                .debug_selector(move || format!("subagent-status-stopped-{id}"))
                .flex_none()
                .child(
                    Icon::new(IconName::Stop)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .tooltip(ui::Tooltip::text(STOPPED_BEFORE_RESULT))
                .into_any_element(),
        ),
        Progress::Started if row.status == ThreadStatus::Failed => Some(
            div()
                .id(SharedString::from(format!("subagent-failed-{id}")))
                .debug_selector(move || format!("subagent-status-failed-{id}"))
                .flex_none()
                .child(
                    Icon::new(IconName::XCircle)
                        .size(IconSize::XSmall)
                        .color(Color::Error),
                )
                .tooltip(ui::Tooltip::text(STOPPED_BEFORE_RESULT))
                .into_any_element(),
        ),
        Progress::Started => None,
    }
}
