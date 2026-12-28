//! What a thread's row says beside its title: the marks, the terminals in the background, what
//! the turn waits for or its status, and the count of active nested threads of a folded parent
//! (B7 of #164), as the reference's `thread-active-child-counts`.

use std::collections::{HashMap, HashSet};

use trama_core::{MergeIndicator, ThreadId, ThreadStatus};
use trama_runtime::{Progress, WaitingOn};
use ui::prelude::*;

use crate::attention::{self, WAITING_FOR_INPUT};
use crate::sidebar_data::{SidebarData, ThreadRow};
use crate::thread_list::SubthreadVisibility;

/// Whether the thread counts as active: its turn runs, or it is a subagent waiting to start.
fn is_active(row: &ThreadRow) -> bool {
    row.status == ThreadStatus::Running || row.progress == Progress::Queued
}

/// A render's index of visible child threads and their activity.
#[derive(Default)]
pub(super) struct ActiveDescendants {
    children: HashMap<ThreadId, Vec<(ThreadId, bool)>>,
}

impl ActiveDescendants {
    pub(super) fn new(data: &SidebarData, shown: SubthreadVisibility) -> Self {
        let mut index = Self::default();
        for row in data.all_threads().filter(|row| shown.shows(row.kind)) {
            if let Some(parent) = row.parent {
                index
                    .children
                    .entry(parent)
                    .or_default()
                    .push((row.id, is_active(row)));
            }
        }
        index
    }

    fn count(&self, thread: ThreadId) -> usize {
        let mut seen = HashSet::from([thread]);
        let mut parents = vec![thread];
        let mut active = 0;
        while let Some(parent) = parents.pop() {
            for &(child, running) in self.children.get(&parent).into_iter().flatten() {
                if seen.insert(child) {
                    active += usize::from(running);
                    parents.push(child);
                }
            }
        }
        active
    }

    pub(super) fn folded_activity(&self, thread: &ThreadRow, folded: bool) -> Option<AnyElement> {
        if !folded || !thread.has_children {
            return None;
        }
        let active = self.count(thread.id);
        (active > 0).then(|| active_children(thread, active))
    }
}

/// How many threads below the thread are active, at any depth, as the reference's
/// `collect_hidden_descendant_activity`: a child of a hidden kind, or an archived one, leaves out
/// the threads below it too.
pub fn active_descendants(
    data: &SidebarData,
    shown: SubthreadVisibility,
    thread: ThreadId,
) -> usize {
    ActiveDescendants::new(data, shown).count(thread)
}

/// The tooltip of the count, as the reference.
pub fn active_children_label(running: bool, active: usize) -> String {
    let threads = if active == 1 { "thread" } else { "threads" };
    let nested = format!("{active} active nested {threads}");
    if running {
        format!("Thread running and {nested}")
    } else {
        nested
    }
}

/// The count of the active nested threads at the end of a folded parent's row, after the
/// running indicator of the parent or, if it is idle, one of its own.
fn active_children(thread: &ThreadRow, active: usize) -> AnyElement {
    let id = thread.id;
    let running = thread.status == ThreadStatus::Running;
    h_flex()
        .id(SharedString::from(format!("active-children-{id}")))
        .debug_selector(move || format!("thread-active-child-counts-{id}-{active}"))
        .flex_none()
        .gap_0p5()
        .when(!running, |this| {
            this.child(
                Icon::new(IconName::LoadCircle)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .child(
            Label::new(active.to_string())
                .size(LabelSize::XSmall)
                .color(Color::Muted),
        )
        .tooltip(ui::Tooltip::text(active_children_label(running, active)))
        .into_any_element()
}

/// The marks of the row: the bookmark and the result of the last merge, with the reference's
/// tooltips.
pub(super) fn marks(thread: &ThreadRow) -> AnyElement {
    let id = thread.id;
    h_flex()
        .flex_none()
        .gap_1()
        .when(thread.marks.bookmarked, |this| {
            this.child(
                div()
                    .debug_selector(move || format!("thread-bookmark-indicator-{id}"))
                    .child(
                        Icon::new(IconName::Bookmark)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
        })
        .when_some(thread.marks.merge, |this, merge| {
            let (name, icon, tint, tooltip) = match merge {
                MergeIndicator::Merged => {
                    ("merged", IconName::Check, Color::Success, "Merged Changes")
                }
                MergeIndicator::Failed => (
                    "failed",
                    IconName::XCircle,
                    Color::Error,
                    "Failed to Merge Changes",
                ),
            };
            this.child(
                div()
                    .id(SharedString::from(format!("land-result-{id}")))
                    .debug_selector(move || format!("thread-land-result-{id}-{name}"))
                    .child(Icon::new(icon).size(IconSize::XSmall).color(tint))
                    .tooltip(ui::Tooltip::text(tooltip)),
            )
        })
        .into_any_element()
}

/// The thread's terminals in the background (#146), as the reference's
/// `thread-background-terminals-status`: the terminal icon, with "1 background terminal running"
/// on hover.
pub(super) fn background_terminals(thread: &ThreadRow) -> Option<AnyElement> {
    let count = thread.background_terminals;
    if count == 0 {
        return None;
    }
    let id = thread.id;
    Some(
        h_flex()
            .id(SharedString::from(format!("background-terminals-{id}")))
            .debug_selector(move || format!("thread-background-terminals-status-{id}-{count}"))
            .flex_none()
            .gap_0p5()
            .child(
                Icon::new(IconName::Terminal)
                    .size(IconSize::XSmall)
                    .color(Color::Accent),
            )
            .when(count > 1, |this| {
                this.child(
                    Label::new(count.to_string())
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
            })
            .tooltip(ui::Tooltip::text(crate::terminal::background_label(count)))
            .into_any_element(),
    )
}

/// What the row says at its end: that the turn waits for the person or for the usage limit, with
/// the time it resumes, or else the status.
pub(super) fn attention_indicator(thread: &ThreadRow) -> Option<AnyElement> {
    let id = thread.id;
    match thread.waiting_on {
        Some(WaitingOn::Person) => Some(
            div()
                .id(SharedString::from(format!("waiting-{id}")))
                .debug_selector(move || format!("thread-waiting-for-input-{id}"))
                .flex_none()
                .child(
                    Label::new(WAITING_FOR_INPUT)
                        .size(LabelSize::XSmall)
                        .color(Color::Warning),
                )
                .into_any_element(),
        ),
        Some(WaitingOn::UsageLimit { resume_at }) => {
            let at = attention::time_of_day(resume_at);
            let selector = format!("thread-usage-limit-{id}-{at}");
            Some(
                h_flex()
                    .id(SharedString::from(format!("usage-limit-{id}")))
                    .debug_selector(move || selector)
                    .flex_none()
                    .gap_0p5()
                    .child(
                        Icon::new(IconName::Clock)
                            .size(IconSize::XSmall)
                            .color(Color::Warning),
                    )
                    .child(Label::new(at).size(LabelSize::XSmall).color(Color::Muted))
                    .tooltip(ui::Tooltip::text(attention::usage_limit_notice(resume_at)))
                    .into_any_element(),
            )
        }
        _ => status_indicator(id, thread.status),
    }
}

/// The indicator of a running or failed thread at the end of its row; an idle thread has none.
fn status_indicator(id: ThreadId, status: ThreadStatus) -> Option<AnyElement> {
    let (name, icon, tint) = match status {
        ThreadStatus::Running => ("running", IconName::LoadCircle, Color::Accent),
        ThreadStatus::Failed => ("failed", IconName::XCircle, Color::Error),
        ThreadStatus::Idle => return None,
    };
    Some(
        div()
            .debug_selector(move || format!("thread-status-{id}-{name}"))
            .flex_none()
            .child(Icon::new(icon).size(IconSize::XSmall).color(tint))
            .into_any_element(),
    )
}
