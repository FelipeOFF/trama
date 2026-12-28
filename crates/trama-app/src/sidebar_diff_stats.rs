//! The diff of the branch on a thread's row (#219, B9 of #164), as the reference's
//! `sidebar-branch-diff`: the lines added and deleted against the default branch, or a warning
//! when they cannot be read. The setting `thread_list.show_diff_stats` turns it on.
//!
//! As the reference, only the threads the app holds loaded have stats: here the ones opened in
//! this run and the ones running, up to [`LOADED_LIMIT`]. The runtime reads them off the
//! interface's thread, one read at a time; the rows only look the results up.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::Task;
use trama_core::{CheckoutId, MutationVersion, ThreadId, ThreadStatus, Timestamp};
use trama_runtime::{BranchStats, DiffError, LineCounts};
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

/// The threads whose turn runs.
fn running(data: &SidebarData) -> impl Iterator<Item = &ThreadRow> {
    data.all_threads()
        .filter(|row| row.status == ThreadStatus::Running && !subagents::is_subagent(row))
}

/// The loaded threads, their stats, and which are due for a read.
#[derive(Debug, Default)]
struct Loaded {
    /// The most recently loaded first.
    recent: Vec<ThreadId>,
    stamps: HashMap<ThreadId, Stamp>,
    values: HashMap<ThreadId, BranchStats>,
    due: HashSet<ThreadId>,
    /// Bumped when the threads are dropped, so a read under way is discarded.
    generation: u64,
}

impl Loaded {
    /// Takes in the open thread and the running ones, drops the ones gone or over the limit, and
    /// marks as due the new ones and the ones whose row changed.
    fn sync(&mut self, data: &SidebarData, selected: Option<ThreadId>) {
        if let Some(thread) = selected {
            self.recent.retain(|id| *id != thread);
            self.recent.insert(0, thread);
        }
        for row in running(data) {
            if !self.recent.contains(&row.id) {
                self.recent.push(row.id);
            }
        }
        self.drop_gone(data, selected);
        for &thread in &self.recent {
            let Some(row) = data.any_thread(thread) else {
                continue;
            };
            let stamp = stamp(row);
            if self.stamps.insert(thread, stamp) != Some(stamp) {
                self.due.insert(thread);
            }
        }
    }

    /// Drops the subagents, the threads no longer listed and, over the limit, the ones loaded
    /// longest ago that neither run nor are open.
    fn drop_gone(&mut self, data: &SidebarData, selected: Option<ThreadId>) {
        self.recent.retain(|&thread| match data.any_thread(thread) {
            Some(row) => !subagents::is_subagent(row),
            None => selected == Some(thread),
        });
        let running: HashSet<ThreadId> = running(data).map(|row| row.id).collect();
        let mut index = self.recent.len();
        while self.recent.len() > LOADED_LIMIT && index > 0 {
            index -= 1;
            let thread = self.recent[index];
            if selected != Some(thread) && !running.contains(&thread) {
                self.recent.remove(index);
            }
        }
        let recent = &self.recent;
        self.stamps.retain(|thread, _| recent.contains(thread));
        self.values.retain(|thread, _| recent.contains(thread));
        self.due.retain(|thread| recent.contains(thread));
    }

    /// Marks as due the open thread and the running ones, or every loaded one.
    fn refresh(&mut self, data: &SidebarData, selected: Option<ThreadId>, all: bool) {
        let running: HashSet<ThreadId> = running(data).map(|row| row.id).collect();
        let due = self
            .recent
            .iter()
            .copied()
            .filter(|thread| all || selected == Some(*thread) || running.contains(thread));
        self.due.extend(due);
    }

    /// The due threads, to read now.
    fn take(&mut self) -> (u64, Vec<ThreadId>) {
        let due = self
            .recent
            .iter()
            .copied()
            .filter(|thread| self.due.remove(thread))
            .collect();
        (self.generation, due)
    }

    /// Keeps the answer of a read, unless the threads were dropped since it started; tells whether
    /// a row changes.
    fn accept(&mut self, generation: u64, stats: Vec<(ThreadId, BranchStats)>) -> bool {
        if generation != self.generation {
            return false;
        }
        let mut changed = false;
        for (thread, stats) in stats {
            if self.recent.contains(&thread) && self.values.get(&thread) != Some(&stats) {
                self.values.insert(thread, stats);
                changed = true;
            }
        }
        changed
    }

    /// Forgets every thread, and the read under way.
    fn clear(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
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
                    this.diff_stats
                        .loaded
                        .refresh(&this.data, this.selected, all);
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
            let Ok((generation, threads)) =
                this.update(cx, |this, _| this.diff_stats.loaded.take())
            else {
                return;
            };
            let runtime = host.runtime().clone();
            let read = host
                .spawn(async move { runtime.branch_stats(threads).await })
                .await;
            this.update(cx, |this, cx| {
                this.diff_stats.reading = None;
                match read {
                    Ok(stats) => {
                        if this.diff_stats.loaded.accept(generation, stats) {
                            cx.notify();
                        }
                    }
                    // The values read before stay, and the next tick reads again.
                    Err(error) => tracing::warn!(%error, "the read of the branch diffs stopped"),
                }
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
        loaded.take().1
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

        loaded.refresh(&data(&rows), Some(rows[2].id), false);
        let due = taken(&mut loaded);
        assert_eq!(due.len(), 2);
        assert!(!due.contains(&rows[0].id));

        loaded.refresh(&data(&rows), Some(rows[2].id), true);
        assert_eq!(taken(&mut loaded).len(), 3);
    }

    #[test]
    fn the_oldest_thread_leaves_over_the_limit_but_not_a_running_one() {
        let mut rows = idle(LOADED_LIMIT + 1);
        rows[0].status = ThreadStatus::Running;
        let mut loaded = Loaded::default();
        for row in &rows {
            loaded.sync(&data(&rows), Some(row.id));
            let (generation, due) = loaded.take();
            loaded.accept(
                generation,
                due.into_iter().map(|id| (id, counts(1))).collect(),
            );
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
        let (generation, _) = loaded.take();
        loaded.clear();
        assert!(!loaded.accept(generation, vec![(rows[0].id, counts(1))]));
        assert!(loaded.values.is_empty(), "read before the setting went off");

        loaded.sync(&data(&rows), Some(rows[1].id));
        let (generation, _) = loaded.take();
        loaded.sync(&data(&rows[..1]), None);
        assert!(!loaded.accept(generation, vec![(rows[1].id, counts(1))]));
        assert!(loaded.values.is_empty(), "the thread is gone");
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
        let (generation, _) = loaded.take();
        assert!(loaded.accept(generation, vec![(rows[0].id, counts(1))]));
        assert!(!loaded.accept(generation, vec![(rows[0].id, counts(1))]));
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
