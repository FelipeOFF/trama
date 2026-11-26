//! What the sidebar lists (L20): the projects of the instance, with their threads, and the
//! threads without a project, each with its status, read from the runtime.

use std::collections::HashMap;

use trama_core::{MergeIndicator, ThreadId, ThreadStatus, WorkspaceId};
use trama_runtime::{Runtime, RuntimeError, ThreadSummary, WaitingOn};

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
}

/// One thread of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub id: ThreadId,
    pub title: String,
    pub status: ThreadStatus,
    /// What its open turn waits for: the person or the usage limit (L18).
    pub waiting_on: Option<WaitingOn>,
    /// Whether a turn ended after the person last opened it.
    pub unread: bool,
    /// The thread above it whose child it is, if it is shown in the list.
    pub parent: Option<ThreadId>,
    /// How deep it sits under the threads of the project: 0 for a thread without a parent.
    pub depth: usize,
    /// Whether child threads sit below it.
    pub has_children: bool,
    /// What the person keeps on it from its menu (#143).
    pub marks: Marks,
    /// Whether it has no project (#155), and so a folder of its own that deleting it removes.
    pub without_project: bool,
}

impl SidebarData {
    /// Reads every workspace of the instance and its threads, and the threads without a project,
    /// leaving the archived ones out.
    pub async fn load(runtime: &Runtime) -> Result<Self, RuntimeError> {
        let listed = runtime.instance_threads().await?;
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
        Ok(Self { projects, threads })
    }

    /// Every thread of the sidebar.
    pub fn all_threads(&self) -> impl Iterator<Item = &ThreadRow> {
        self.projects
            .iter()
            .flat_map(|project| &project.threads)
            .chain(&self.threads)
    }

    /// The thread with the id, if the sidebar lists it.
    pub fn thread(&self, id: ThreadId) -> Option<&ThreadRow> {
        self.all_threads().find(|row| row.id == id)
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
            title: summary.thread.title.unwrap_or_else(|| UNTITLED.to_owned()),
            status: summary.status,
            waiting_on: summary.waiting_on,
            unread: summary.unread,
            parent: parent_row.and(parent),
            depth,
            has_children: false,
            marks: Marks {
                pinned: summary.pinned,
                bookmarked: summary.bookmarked,
                merge: summary.merge,
            },
            without_project: false,
        });
    }
    rows
}
