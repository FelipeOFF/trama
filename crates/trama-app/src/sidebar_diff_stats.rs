//! The diff of the branch on a thread's row (#219, B9 of #164), as the reference's
//! `sidebar-branch-diff`: the lines added and deleted against the default branch, or a warning
//! when they cannot be read. The setting `thread_list.show_diff_stats` turns it on.
//!
//! As the reference, only the threads the app holds loaded have stats: here the ones opened in
//! this run and the ones running, up to [`LOADED_LIMIT`]. The runtime reads them off the
//! interface's thread, one read at a time; the rows only look the results up.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::ControlFlow::{Break, Continue};
use std::time::Duration;

use gpui::Task;
use trama_core::{CheckoutId, MutationVersion, ThreadId, ThreadStatus, Timestamp};
use trama_runtime::{BranchStats, BranchStatsRead, DiffError, LineCounts};
use ui::prelude::*;

use super::{Sidebar, subagents};
use crate::sidebar_data::{SidebarData, ThreadRow};
use crate::thread_changes::{error_detail, error_text};

/// How often the open thread and the running ones are read again, as the Changes panel.
pub const DIFF_REFRESH_INTERVAL: Duration = Duration::from_secs(2);
/// How many ticks of [`DIFF_REFRESH_INTERVAL`] pass between reads of the other loaded threads.
const IDLE_TICKS: u32 = 15;
/// The wait before a read, so changes that come together are read once, as the reference's.
const DEBOUNCE: Duration = Duration::from_millis(200);
/// How many threads the sidebar holds stats for.
const LOADED_LIMIT: usize = 16;

/// The tooltip of the counts, as the reference.
pub const BRANCH_DIFF_TOOLTIP: &str = "Changes against the default base branch";

/// The tooltip of the warning, as the reference.
pub fn unavailable_label(error: &DiffError) -> String {
    let reason = match error {
        DiffError::Unresolved(reason) | DiffError::Unreadable(reason) => Some(reason.clone()),
        _ => error_detail(error),
    };
    let mut label = format!("Couldn't load branch diff stats: {}", error_text(error));
    if let Some(reason) = reason {
        label.push_str(". ");
        label.push_str(&reason);
    }
    label
}

/// The number with the thousands separated, as the reference's.
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// What of a row, when it changes, asks for the stats again: its turn started or ended, its
/// transcript moved, or it works in another checkout.
type Stamp = (ThreadStatus, MutationVersion, CheckoutId, Option<Timestamp>);

const fn stamp(row: &ThreadRow) -> Stamp {
    (
        row.status,
        row.mutation_version,
        row.checkout_id,
        row.times.last_response,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Request {
    thread: ThreadId,
    version: u64,
}

#[derive(Debug)]
struct Entry {
    stamp: Stamp,
    version: u64,
    priority: usize,
    running: bool,
}

/// The loaded threads, their stats, and which are due for a read.
#[derive(Debug, Default)]
struct Loaded {
    recent: Vec<ThreadId>,
    entries: HashMap<ThreadId, Entry>,
    values: HashMap<ThreadId, BranchStats>,
    due: HashSet<ThreadId>,
    version: u64,
}

impl Loaded {
    fn sync(&mut self, data: &SidebarData, selected: Option<ThreadId>) {
        let rows = data
            .all_threads()
            .map(|row| (row, false))
            .chain(data.archived.iter().map(|row| (row, true)));
        self.sync_rows(rows, selected);
    }

    fn sync_rows<'a>(
        &mut self,
        rows: impl Iterator<Item = (&'a ThreadRow, bool)>,
        selected: Option<ThreadId>,
    ) {
        let mut by_id = HashMap::new();
        let mut running = Vec::new();
        for (row, archived) in rows {
            if subagents::is_subagent(row) {
                continue;
            }
            let active = !archived && row.status == ThreadStatus::Running;
            by_id.insert(row.id, (row, active));
            if active && Some(row.id) != selected {
                running.push(row);
            }
        }
        running.sort_by_key(|row| {
            Reverse((
                row.times.last_prompted.unwrap_or(row.times.created),
                row.times.created,
            ))
        });
        let selected = selected.filter(|thread| by_id.contains_key(thread));
        let prioritized: Vec<_> = selected
            .into_iter()
            .chain(running.into_iter().map(|row| row.id))
            .chain(self.recent.iter().copied().filter(|id| {
                Some(*id) != selected && by_id.get(id).is_some_and(|(_, active)| !active)
            }))
            .take(LOADED_LIMIT)
            .collect();
        let retained: HashSet<_> = prioritized.iter().copied().collect();
        self.entries.retain(|id, _| retained.contains(id));
        self.values.retain(|id, _| retained.contains(id));
        self.due.retain(|id| retained.contains(id));
        self.recent
            .retain(|id| retained.contains(id) && Some(*id) != selected);
        self.recent.splice(..0, selected);
        for (priority, id) in prioritized.into_iter().enumerate() {
            if !self.recent.contains(&id) {
                self.recent.push(id);
            }
            let (row, running) = by_id[&id];
            self.update_entry(id, stamp(row), priority, running);
        }
    }

    fn update_entry(&mut self, id: ThreadId, stamp: Stamp, priority: usize, running: bool) {
        let old = self.entries.get(&id);
        if old.is_none_or(|entry| entry.stamp != stamp) {
            self.due.insert(id);
        }
        let version = if let Some(entry) = old.filter(|entry| entry.stamp.2 == stamp.2) {
            entry.version
        } else {
            self.values.remove(&id);
            self.version += 1;
            self.version
        };
        self.entries.insert(
            id,
            Entry {
                stamp,
                version,
                priority,
                running,
            },
        );
    }

    fn refresh(&mut self, selected: Option<ThreadId>, all: bool) {
        self.due
            .extend(self.entries.iter().filter_map(|(&thread, entry)| {
                (all || selected == Some(thread) || entry.running).then_some(thread)
            }));
    }

    fn request(&self, thread: ThreadId) -> Option<Request> {
        self.entries.get(&thread).map(|entry| Request {
            thread,
            version: entry.version,
        })
    }

    fn take(&mut self) -> Vec<Request> {
        let mut requests: Vec<_> = std::mem::take(&mut self.due)
            .into_iter()
            .filter_map(|thread| self.request(thread))
            .collect();
        requests.sort_by_key(|request| self.entries[&request.thread].priority);
        requests
    }

    fn accept(&mut self, request: Request, stats: BranchStats) -> bool {
        if self.request(request.thread) != Some(request)
            || self.values.get(&request.thread) == Some(&stats)
        {
            return false;
        }
        self.values.insert(request.thread, stats);
        true
    }

    fn clear(&mut self) {
        *self = Self {
            version: self.version,
            ..Self::default()
        };
    }
}

struct Pending {
    request: Request,
    read: Option<BranchStatsRead>,
}

struct Queue {
    pending: VecDeque<Pending>,
    finished: HashSet<Request>,
}

impl Queue {
    fn new(requests: Vec<Request>) -> Self {
        Self {
            pending: requests
                .into_iter()
                .map(|request| Pending {
                    request,
                    read: None,
                })
                .collect(),
            finished: HashSet::new(),
        }
    }

    /// Gives the selected thread the next checkout, even in the middle of an idle thread.
    fn next(&mut self, loaded: &mut Loaded, selected: Option<ThreadId>) -> Option<Pending> {
        self.pending
            .retain(|pending| loaded.request(pending.request.thread) == Some(pending.request));
        if let Some(request) = selected.and_then(|thread| loaded.request(thread)) {
            if let Some(index) = self
                .pending
                .iter()
                .position(|pending| pending.request == request)
            {
                return self.pending.remove(index);
            }
            if !self.finished.contains(&request) && loaded.due.remove(&request.thread) {
                return Some(Pending {
                    request,
                    read: None,
                });
            }
        }
        self.pending.pop_front()
    }
}

// Dropping the GPUI task also cancels the Tokio step if it is still waiting for the diff lock.
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The sidebar's state of the branch diffs.
#[derive(Default)]
pub(super) struct DiffStats {
    loaded: Loaded,
    /// The read under way; at most one.
    reading: Option<Task<()>>,
    /// The clock of the refreshes, only with the setting on.
    ticking: Option<Task<()>>,
}

impl Sidebar {
    /// The stats of the thread's row, once read.
    pub fn branch_stats(&self, thread: ThreadId) -> Option<&BranchStats> {
        self.diff_stats.loaded.values.get(&thread)
    }

    /// Shows or hides the branch diff of the rows, and keeps the choice. Hidden, nothing reads
    /// them.
    pub fn set_show_diff_stats(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.settings.set_show_diff_stats(shown);
        if shown {
            self.start_diff_stats(cx);
        } else {
            self.diff_stats.ticking = None;
            self.diff_stats.reading = None;
            self.diff_stats.loaded.clear();
        }
        cx.notify();
    }

    /// Starts reading the branch diffs, if the setting asks for them.
    pub(super) fn start_diff_stats(&mut self, cx: &Context<Self>) {
        if !self.settings.list.show_diff_stats {
            return;
        }
        self.diff_stats.ticking = Some(cx.spawn(async move |this, cx| {
            for tick in 1_u32.. {
                cx.background_executor().timer(DIFF_REFRESH_INTERVAL).await;
                let ticked = this.update(cx, |this, cx| {
                    let all = tick.is_multiple_of(IDLE_TICKS);
                    this.diff_stats.loaded.refresh(this.selected, all);
                    this.read_diff_stats(cx);
                });
                if ticked.is_err() {
                    break;
                }
            }
        }));
        self.sync_diff_stats(cx);
    }

    /// Follows the threads and the selection, and reads what became due.
    pub(super) fn sync_diff_stats(&mut self, cx: &Context<Self>) {
        if !self.settings.list.show_diff_stats {
            return;
        }
        self.diff_stats.loaded.sync(&self.data, self.selected);
        self.read_diff_stats(cx);
    }

    fn read_diff_stats(&mut self, cx: &Context<Self>) {
        if self.diff_stats.reading.is_some() || self.diff_stats.loaded.due.is_empty() {
            return;
        }
        let host = std::sync::Arc::clone(&self.host);
        self.diff_stats.reading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let Ok(requests) = this.update(cx, |this, _| this.diff_stats.loaded.take()) else {
                return;
            };
            let runtime = host.runtime().clone();
            let mut pass = runtime.branch_stats_pass();
            let mut queue = Queue::new(requests);
            while let Ok(Some(pending)) = this.update(cx, |this, _| {
                queue.next(&mut this.diff_stats.loaded, this.selected)
            }) {
                let request = pending.request;
                let step = host.spawn(async move {
                    let mut read = match pending.read {
                        Some(read) => read,
                        None => match pass.prepare(request.thread).await {
                            Ok(read) => read,
                            Err(stats) => return (pass, Break(stats)),
                        },
                    };
                    let step = pass.advance(&mut read).await.map_or(Continue(read), Break);
                    (pass, step)
                });
                let _abort = AbortOnDrop(step.abort_handle());
                let (continued, result) = match step.await {
                    Ok(step) => step,
                    Err(error) => {
                        tracing::warn!(%error, "the read of the branch diffs stopped");
                        break;
                    }
                };
                pass = continued;
                match result {
                    Continue(read) => queue.pending.push_front(Pending {
                        request,
                        read: Some(read),
                    }),
                    Break(stats) => {
                        queue.finished.insert(request);
                        if this
                            .update(cx, |this, cx| {
                                if this.diff_stats.loaded.accept(request, stats) {
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            this.update(cx, |this, cx| {
                this.diff_stats.reading = None;
                this.read_diff_stats(cx);
            })
            .ok();
        }));
    }

    /// The counts, or the warning, on the thread's row. A branch without changes shows nothing.
    pub(super) fn render_diff_stats(&self, thread: &ThreadRow, listed: bool) -> Option<AnyElement> {
        let id = thread.id;
        let stats = self.branch_stats(id).filter(|_| listed)?;
        let (content, tooltip) = match stats {
            BranchStats::Counts(counts) if *counts == LineCounts::default() => return None,
            BranchStats::Counts(counts) => (
                line_counts(id, *counts),
                SharedString::from(BRANCH_DIFF_TOOLTIP),
            ),
            BranchStats::Unavailable(error) => {
                (warning(id), SharedString::from(unavailable_label(error)))
            }
        };
        Some(
            div()
                .id(SharedString::from(format!("branch-diff-{id}")))
                .debug_selector(move || format!("sidebar-branch-diff-{id}"))
                .flex_none()
                .child(content)
                .tooltip(ui::Tooltip::text(tooltip))
                .into_any_element(),
        )
    }
}

/// "+N −N", both whenever the branch changed, as the reference's.
fn line_counts(id: ThreadId, counts: LineCounts) -> AnyElement {
    let LineCounts { added, deleted } = counts;
    h_flex()
        .debug_selector(move || format!("branch-diff-counts-{id}-{added}-{deleted}"))
        .gap_1()
        .child(
            Label::new(format!("+{}", grouped(added)))
                .size(LabelSize::XSmall)
                .color(Color::Created),
        )
        .child(
            Label::new(format!("\u{2212}{}", grouped(deleted)))
                .size(LabelSize::XSmall)
                .color(Color::Deleted),
        )
        .into_any_element()
}

fn warning(id: ThreadId) -> AnyElement {
    div()
        .debug_selector(move || format!("branch-diff-unavailable-{id}"))
        .child(
            Icon::new(IconName::Warning)
                .size(IconSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use trama_runtime::{NoDefaultBranch, Progress};

    use super::*;
    use crate::sidebar_data::{Marks, Times};

    fn row(status: ThreadStatus) -> ThreadRow {
        ThreadRow {
            id: ThreadId::new(),
            checkout_id: CheckoutId::new(),
            title: "A thread".to_owned(),
            status,
            mutation_version: MutationVersion::INITIAL,
            waiting_on: None,
            unread: false,
            parent: None,
            depth: 0,
            has_children: false,
            marks: Marks::default(),
            without_project: true,
            kind: None,
            times: Times {
                created: Timestamp::from_millis(0),
                last_prompted: None,
                last_response: None,
            },
            tags: Vec::new(),
            background_terminals: 0,
            progress: Progress::Started,
        }
    }

    fn data(rows: &[ThreadRow]) -> SidebarData {
        SidebarData {
            threads: rows.to_vec(),
            ..SidebarData::default()
        }
    }

    fn counts(added: usize) -> BranchStats {
        BranchStats::Counts(LineCounts { added, deleted: 0 })
    }

    fn idle(count: usize) -> Vec<ThreadRow> {
        (0..count).map(|_| row(ThreadStatus::Idle)).collect()
    }

    fn taken(loaded: &mut Loaded) -> Vec<ThreadId> {
        loaded
            .take()
            .into_iter()
            .map(|request| request.thread)
            .collect()
    }

    #[test]
    fn only_the_open_and_the_running_threads_are_loaded() {
        let rows = [
            row(ThreadStatus::Idle),
            row(ThreadStatus::Running),
            row(ThreadStatus::Idle),
        ];
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(rows[2].id));
        assert_eq!(taken(&mut loaded), [rows[2].id, rows[1].id]);

        loaded.sync(&data(&rows), Some(rows[2].id));
        assert_eq!(taken(&mut loaded), [], "nothing changed");
    }

    #[test]
    fn a_thread_is_due_again_when_its_turn_ends() {
        let mut rows = [row(ThreadStatus::Running)];
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), None);
        assert_eq!(taken(&mut loaded).len(), 1);

        rows[0].status = ThreadStatus::Idle;
        loaded.sync(&data(&rows), None);
        assert_eq!(taken(&mut loaded), [rows[0].id], "it stays loaded");
    }

    #[test]
    fn the_refresh_reads_the_open_and_running_threads_and_at_times_all() {
        let rows = [
            row(ThreadStatus::Idle),
            row(ThreadStatus::Running),
            row(ThreadStatus::Idle),
        ];
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(rows[0].id));
        loaded.sync(&data(&rows), Some(rows[2].id));
        taken(&mut loaded);

        loaded.refresh(Some(rows[2].id), false);
        let due = taken(&mut loaded);
        assert_eq!(due.len(), 2);
        assert!(!due.contains(&rows[0].id));

        loaded.refresh(Some(rows[2].id), true);
        assert_eq!(taken(&mut loaded).len(), 3);
    }

    #[test]
    fn the_oldest_thread_leaves_over_the_limit_but_not_a_running_one() {
        let mut rows = idle(LOADED_LIMIT + 1);
        rows[0].status = ThreadStatus::Running;
        let mut loaded = Loaded::default();
        for row in &rows {
            loaded.sync(&data(&rows), Some(row.id));
            for request in loaded.take() {
                loaded.accept(request, counts(1));
            }
        }
        assert_eq!(loaded.values.len(), LOADED_LIMIT);
        assert!(loaded.values.contains_key(&rows[0].id), "it runs");
        assert!(!loaded.values.contains_key(&rows[1].id), "the oldest");
    }

    #[test]
    fn a_late_answer_does_not_bring_back_a_dropped_thread() {
        let rows = idle(2);
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(rows[0].id));
        let request = loaded.take()[0];
        loaded.clear();
        assert!(!loaded.accept(request, counts(1)));
        assert!(loaded.values.is_empty(), "read before the setting went off");

        loaded.sync(&data(&rows), Some(rows[1].id));
        let request = loaded.take()[0];
        loaded.sync(&data(&rows[..1]), None);
        assert!(!loaded.accept(request, counts(1)));
        assert!(loaded.values.is_empty(), "the thread is gone");
    }

    #[test]
    fn diff_stats_reject_an_old_checkout_and_a_reloaded_thread() {
        let mut rows = idle(2);
        let id = rows[0].id;
        let other = rows[1].id;
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(other));
        loaded.sync(&data(&rows), Some(id));
        let requests = loaded.take();
        assert!(loaded.accept(requests[0], counts(1)));

        rows[0].checkout_id = CheckoutId::new();
        loaded.sync(&data(&rows), Some(id));
        assert!(!loaded.values.contains_key(&id));
        assert!(!loaded.accept(requests[0], counts(2)));
        assert!(
            loaded.accept(requests[1], counts(3)),
            "the other thread is still current"
        );

        let current = loaded.take()[0];
        loaded.sync(&data(&rows[1..]), Some(other));
        loaded.sync(&data(&rows), Some(id));
        assert!(!loaded.accept(current, counts(4)));
        assert!(!loaded.values.contains_key(&id));
        let reloaded = loaded.take()[0];
        assert!(loaded.accept(reloaded, counts(5)));
    }

    #[test]
    fn diff_stats_limit_includes_the_selected_thread_and_the_newest_running_threads() {
        let mut rows: Vec<_> = (0..18)
            .map(|index| {
                let mut row = row(ThreadStatus::Running);
                row.times.last_prompted = Some(Timestamp::from_millis(index));
                row
            })
            .collect();
        rows.push(row(ThreadStatus::Idle));
        let selected = rows[18].id;
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(selected));
        let expected: Vec<_> = std::iter::once(selected)
            .chain(rows[3..18].iter().rev().map(|row| row.id))
            .collect();
        assert_eq!(taken(&mut loaded), expected);
        assert_eq!(loaded.entries.len(), LOADED_LIMIT);
    }

    #[test]
    fn diff_stats_promote_the_selection_before_the_next_checkout_of_a_paused_thread() {
        let rows = idle(3);
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(rows[1].id));
        loaded.sync(&data(&rows), Some(rows[0].id));
        let mut queue = Queue::new(loaded.take());
        let in_progress = queue.next(&mut loaded, None).unwrap();
        assert_eq!(in_progress.request.thread, rows[0].id);
        queue.pending.push_front(in_progress);

        loaded.sync(&data(&rows), Some(rows[2].id));
        let selected = queue.next(&mut loaded, Some(rows[2].id)).unwrap();
        assert_eq!(selected.request.thread, rows[2].id);
        queue.finished.insert(selected.request);
        loaded.refresh(Some(rows[2].id), false);
        let resumed = queue.next(&mut loaded, Some(rows[2].id)).unwrap();
        assert_eq!(resumed.request.thread, rows[0].id);
        assert!(
            loaded.due.contains(&rows[2].id),
            "the next pass keeps the refresh"
        );
    }

    #[test]
    fn diff_stats_sync_reads_each_row_once_including_archived_rows() {
        let mut loaded = Loaded::default();
        let mut rows = idle(100);
        rows[15].status = ThreadStatus::Running;
        rows[99].status = ThreadStatus::Running;
        let mut visited = 0;
        loaded.sync_rows(
            rows.iter().enumerate().map(|(index, row)| {
                visited += 1;
                (row, index >= 98)
            }),
            Some(rows[98].id),
        );
        assert_eq!(visited, rows.len());
        assert_eq!(taken(&mut loaded), [rows[98].id, rows[15].id]);
    }

    #[test]
    fn a_subagent_has_no_stats() {
        let mut child = row(ThreadStatus::Running);
        child.kind = Some(trama_runtime::ChildKind::Subagent);
        child.parent = Some(ThreadId::new());
        let mut loaded = Loaded::default();
        loaded.sync(&data(std::slice::from_ref(&child)), Some(child.id));
        assert_eq!(taken(&mut loaded), []);
    }

    #[test]
    fn an_answer_that_changes_nothing_does_not_draw_again() {
        let rows = idle(1);
        let mut loaded = Loaded::default();
        loaded.sync(&data(&rows), Some(rows[0].id));
        let request = loaded.take()[0];
        assert!(loaded.accept(request, counts(1)));
        assert!(!loaded.accept(request, counts(1)));
    }

    #[test]
    fn the_counts_separate_the_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1234), "1,234");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn the_warning_says_why_the_stats_are_missing() {
        assert_eq!(
            unavailable_label(&DiffError::NoDefaultBranch(NoDefaultBranch::Unset)),
            "Couldn't load branch diff stats: Couldn't find the default comparison branch. No \
             default comparison branch. Add a Git remote or set `init.defaultBranch`."
        );
        assert_eq!(
            unavailable_label(&DiffError::Unreadable("bad object".to_owned())),
            "Couldn't load branch diff stats: Diff contents could not be loaded. bad object"
        );
    }
}
