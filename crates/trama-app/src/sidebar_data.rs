//! What the sidebar lists (L20): the projects of the instance, with their threads, and the
//! threads without a project, each with its status, read from the runtime.

use std::collections::HashMap;

use trama_core::{
    CheckoutId, MergeIndicator, MutationVersion, Tag, TagColor, TagId, ThreadId, ThreadStatus,
    Timestamp, WorkspaceId,
};
use trama_runtime::{
    ChildKind, Progress, Runtime, RuntimeError, ThreadOrder, ThreadSummary, WaitingOn,
};

/// The title of a thread that has none yet, as in the reference.
pub const UNTITLED: &str = "Untitled Thread";

/// The sidebar's content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SidebarData {
    /// The workspaces, the one opened most recently first.
    pub projects: Vec<Project>,
    /// The threads without a project (#155), the most recent first, each child thread right below
    /// its parent.
    pub threads: Vec<ThreadRow>,
    /// The archived threads, which only the grouping by state lists, under "Archive" (#144): the
    /// most recent first, each child thread right below its parent.
    pub archived: Vec<ThreadRow>,
    /// The workspace of each archived thread that has one, which the History filters by (#217).
    pub archived_workspaces: HashMap<ThreadId, WorkspaceId>,
    /// The tags of the instance (#145), the oldest first.
    pub tags: Vec<Tag>,
    /// The tag each color shortcut of the thread's menu applies, once chosen (#160).
    pub color_shortcuts: HashMap<TagColor, TagId>,
}

/// A workspace and its threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: WorkspaceId,
    pub name: String,
    /// The threads, the most recent first, each child thread right below its parent.
    pub threads: Vec<ThreadRow>,
}

/// What the person keeps on a thread from its menu (#143): whether it is pinned and bookmarked,
/// and how its last merge ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    pub pinned: bool,
    pub bookmarked: bool,
    pub merge: Option<MergeIndicator>,
    /// The place of the thread in the order the person dragged (#144), the smallest first.
    pub manual_position: Option<i64>,
    pub pinned_position: Option<i64>,
}

/// One thread of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub id: ThreadId,
    pub checkout_id: CheckoutId,
    pub title: String,
    pub status: ThreadStatus,
    /// Changes when another process flushes transcript updates to the database.
    pub mutation_version: MutationVersion,
    /// What its open turn waits for: the person or the usage limit (L18).
    pub waiting_on: Option<WaitingOn>,
    /// Whether a turn ended after the person last opened it.
    pub unread: bool,
    /// The thread above it whose child it is, even if the parent is archived.
    pub parent: Option<ThreadId>,
    /// The visual depth. A thread whose parent is hidden has depth 0.
    pub depth: usize,
    /// Whether child threads sit below it.
    pub has_children: bool,
    /// What the person keeps on it from its menu (#143).
    pub marks: Marks,
    /// Whether it has no project (#155), and so a folder of its own that deleting it removes.
    pub without_project: bool,
    /// What kind of child thread it is, or `None` for a top-level thread (L53).
    pub kind: Option<ChildKind>,
    /// The times the sidebar sorts and groups it by (#144).
    pub times: Times,
    /// Its tags (#145), in the order of the instance's tags.
    pub tags: Vec<TagId>,
    /// How many of its terminals run in the background (#146), in this process.
    pub background_terminals: usize,
    /// How far its turns went, which the row of a subagent shows (#169).
    pub progress: Progress,
}

/// When a thread was created, last prompted and last answered: what "Sort By" orders it by and
/// the grouping by time places it with (#144).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    pub created: Timestamp,
    pub last_prompted: Option<Timestamp>,
    pub last_response: Option<Timestamp>,
}

impl SidebarData {
    /// Reads every workspace and the visible and archived threads in one snapshot.
    pub async fn load(runtime: &Runtime) -> Result<Self, RuntimeError> {
        let (listed, archived) = runtime.instance_threads_with_archive().await?;
        let mut archived_workspaces = HashMap::new();
        let mut archived_rows: Vec<ThreadRow> = Vec::new();
        for project in archived.projects {
            let workspace = project.workspace.id;
            let listed = rows(project.threads);
            archived_workspaces.extend(listed.iter().map(|row| (row.id, workspace)));
            archived_rows.extend(listed);
        }
        let mut loose = rows(archived.threads);
        for row in &mut loose {
            row.without_project = true;
        }
        archived_rows.extend(loose);
        let projects = listed
            .projects
            .into_iter()
            .map(|project| {
                let workspace = project.workspace;
                Project {
                    id: workspace.id,
                    name: workspace.name,
                    threads: rows(project.threads),
                }
            })
            .collect();
        let mut threads = rows(listed.threads);
        for row in &mut threads {
            row.without_project = true;
        }
        let tags = runtime.thread_tags().await?;
        let mut data = Self {
            projects,
            threads,
            archived: archived_rows,
            archived_workspaces,
            tags: Vec::new(),
            color_shortcuts: HashMap::new(),
        };
        let counts = runtime.background_terminal_counts();
        for row in data.rows_mut() {
            row.tags = tags.of(row.id).to_vec();
            row.background_terminals = counts.get(&row.id).copied().unwrap_or_default();
        }
        data.tags = tags.tags;
        data.color_shortcuts = tags.color_shortcuts;
        Ok(data)
    }

    fn rows_mut(&mut self) -> impl Iterator<Item = &mut ThreadRow> {
        self.projects
            .iter_mut()
            .flat_map(|project| &mut project.threads)
            .chain(&mut self.threads)
            .chain(&mut self.archived)
    }

    /// The tag with the id.
    pub fn tag(&self, id: TagId) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.id == id)
    }

    /// The threads below the thread, at any depth, archived or not.
    pub fn descendants(&self, thread: ThreadId) -> Vec<&ThreadRow> {
        let every: Vec<&ThreadRow> = self.all_threads().chain(&self.archived).collect();
        let mut found = Vec::new();
        let mut parents = vec![thread];
        while let Some(parent) = parents.pop() {
            for row in every.iter().filter(|row| row.parent == Some(parent)) {
                parents.push(row.id);
                found.push(*row);
            }
        }
        found
    }

    /// Whether the thread has tags and threads below it that miss one of them: what "Apply Tag
    /// to Subthreads" would change, as the reference's `thread_tags_cover_subthreads`.
    pub fn subthreads_miss_tags(&self, thread: ThreadId) -> bool {
        let Some(row) = self.any_thread(thread).filter(|row| !row.tags.is_empty()) else {
            return false;
        };
        self.descendants(thread)
            .iter()
            .any(|below| row.tags.iter().any(|tag| !below.tags.contains(tag)))
    }

    /// Every thread of the sidebar.
    pub fn all_threads(&self) -> impl Iterator<Item = &ThreadRow> {
        self.projects
            .iter()
            .flat_map(|project| &project.threads)
            .chain(&self.threads)
    }

    /// The thread with the id, if the sidebar lists it, archived threads left out.
    pub fn thread(&self, id: ThreadId) -> Option<&ThreadRow> {
        self.all_threads().find(|row| row.id == id)
    }

    /// The thread with the id, archived or not, to change it in place.
    pub fn thread_mut(&mut self, id: ThreadId) -> Option<&mut ThreadRow> {
        self.rows_mut().find(|row| row.id == id)
    }

    /// The thread with the id, archived or not.
    pub fn any_thread(&self, id: ThreadId) -> Option<&ThreadRow> {
        self.all_threads()
            .chain(&self.archived)
            .find(|row| row.id == id)
    }

    /// Applies a committed reorder without waiting for the next snapshot.
    pub fn apply_order(&mut self, order: &ThreadOrder) {
        for row in self
            .projects
            .iter_mut()
            .flat_map(|project| &mut project.threads)
            .chain(&mut self.threads)
            .chain(&mut self.archived)
        {
            if let Some(&position) = order.ordinary.get(&row.id) {
                row.marks.manual_position = Some(position);
            }
            if let Some(&position) = order.pinned.get(&row.id) {
                row.marks.pinned_position = Some(position);
            }
        }
    }
}

/// The rows of a list where each child thread comes right below its parent: the depth comes from
/// the parent, and a parent knows it has children.
pub fn rows(threads: impl IntoIterator<Item = ThreadSummary>) -> Vec<ThreadRow> {
    let mut rows: Vec<ThreadRow> = Vec::new();
    let mut positions: HashMap<ThreadId, usize> = HashMap::new();
    for summary in threads {
        let (id, parent) = (summary.thread.id, summary.parent);
        let parent_row = parent.and_then(|id| positions.get(&id).copied());
        let depth = parent_row.map_or(0, |index| {
            let row = &mut rows[index];
            row.has_children = true;
            row.depth + 1
        });
        positions.insert(id, rows.len());
        rows.push(ThreadRow {
            id,
            checkout_id: summary.thread.checkout_id,
            title: summary.thread.title.unwrap_or_else(|| UNTITLED.to_owned()),
            status: summary.status,
            mutation_version: summary.thread.mutation_version,
            waiting_on: summary.waiting_on,
            unread: summary.unread,
            parent,
            depth,
            has_children: false,
            marks: Marks {
                pinned: summary.pinned,
                bookmarked: summary.bookmarked,
                merge: summary.merge,
                manual_position: summary.manual_position,
                pinned_position: summary.pinned_position,
            },
            without_project: false,
            kind: summary.child_kind,
            times: Times {
                created: summary.thread.created_at,
                last_prompted: summary.thread.last_prompted_at,
                last_response: summary.last_response_at,
            },
            tags: Vec::new(),
            background_terminals: 0,
            progress: summary.progress,
        });
    }
    rows
}
