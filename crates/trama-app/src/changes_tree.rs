//! The rows of the Changes panel (#206), apart from GPUI.
//!
//! The changed files of each project show in a tree of folders, as the reference's
//! `changes_panel`. Folders come before files, each in
//! alphabetical order without regard to case; a chain of folders with a single child folder each
//! shows in one row, as the Project panel's; a folder the person collapsed hides its rows. With more
//! than one project, each starts with a row of its name.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use trama_core::CheckoutId;
use trama_runtime::{DiffError, FileStatus, LineCounts, ProjectDiff};

/// What a row shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// A project's name, when the thread has more than one.
    Project,
    /// A checkout without Git, shown alongside the other projects (L198).
    UnavailableProject { continuation: bool },
    /// A folder, with the lines added and deleted in the files under it.
    Dir { expanded: bool, counts: LineCounts },
    File {
        counts: LineCounts,
        status: FileStatus,
    },
}

/// A row of the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub checkout: CheckoutId,
    /// The path relative to the project's root: the file's, or the last folder of the row.
    pub path: PathBuf,
    /// The name shown: the file's, the folders' joined by `/`, or the project's.
    pub label: String,
    pub depth: usize,
    pub kind: RowKind,
}

impl Row {
    pub const fn is_file(&self) -> bool {
        matches!(self.kind, RowKind::File { .. })
    }

    pub const fn is_selectable(&self) -> bool {
        !matches!(self.kind, RowKind::UnavailableProject { .. })
    }
}

/// A folder of the tree, with its folders and files by name.
#[derive(Debug, Default)]
struct Dir {
    dirs: BTreeMap<String, Self>,
    files: Vec<(String, LineCounts, FileStatus)>,
}

/// The rows of the projects' changed files; the folders in `collapsed`, by project and path,
/// hide their rows.
pub fn rows(projects: &[&ProjectDiff], collapsed: &HashSet<(CheckoutId, PathBuf)>) -> Vec<Row> {
    let headers = projects.len() > 1;
    let mut rows = Vec::new();
    for project in projects {
        if headers {
            rows.push(Row {
                checkout: project.checkout,
                path: PathBuf::new(),
                label: project.name.clone(),
                depth: 0,
                kind: RowKind::Project,
            });
        }
        let Ok(files) = &project.changes else {
            if headers && project.changes == Err(DiffError::Unavailable) {
                // The full message fits even at the drawer's minimum width.
                rows.extend(
                    ["Comparison unavailable", "with this checkout"]
                        .into_iter()
                        .enumerate()
                        .map(|(line, label)| Row {
                            checkout: project.checkout,
                            path: PathBuf::new(),
                            label: label.to_owned(),
                            depth: 1,
                            kind: RowKind::UnavailableProject {
                                continuation: line > 0,
                            },
                        }),
                );
            }
            continue;
        };
        let mut root = Dir::default();
        for file in files {
            insert(&mut root, &file.path, file.counts, file.status);
        }
        let walk = Walk {
            checkout: project.checkout,
            collapsed,
        };
        walk.visit(&root, Path::new(""), usize::from(headers), &mut rows);
    }
    rows
}

impl Dir {
    /// The lines added and deleted in every file under the folder, as the reference's
    /// `subtree_line_counts`.
    fn counts(&self) -> LineCounts {
        let mut total = LineCounts::default();
        for (_, counts, _) in &self.files {
            total += *counts;
        }
        for dir in self.dirs.values() {
            total += dir.counts();
        }
        total
    }
}

fn insert(root: &mut Dir, path: &Path, counts: LineCounts, status: FileStatus) {
    let mut names: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let Some(name) = names.pop() else {
        return;
    };
    let mut dir = root;
    for folder in names {
        dir = dir.dirs.entry(folder).or_default();
    }
    dir.files.push((name, counts, status));
}

fn by_name(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

struct Walk<'a> {
    checkout: CheckoutId,
    collapsed: &'a HashSet<(CheckoutId, PathBuf)>,
}

impl Walk<'_> {
    fn visit(&self, dir: &Dir, path: &Path, depth: usize, rows: &mut Vec<Row>) {
        let mut dirs: Vec<_> = dir.dirs.iter().collect();
        dirs.sort_by(|a, b| by_name(a.0, b.0));
        for (name, mut child) in dirs {
            let mut child_path = path.join(name);
            let mut label = name.clone();
            // A chain of single folders shows in one row.
            while child.files.is_empty() && child.dirs.len() == 1 {
                let Some((next, grandchild)) = child.dirs.iter().next() else {
                    break;
                };
                child_path.push(next);
                label = format!("{label}/{next}");
                child = grandchild;
            }
            let expanded = !self
                .collapsed
                .contains(&(self.checkout, child_path.clone()));
            rows.push(Row {
                checkout: self.checkout,
                path: child_path.clone(),
                label,
                depth,
                kind: RowKind::Dir {
                    expanded,
                    counts: child.counts(),
                },
            });
            if expanded {
                self.visit(child, &child_path, depth + 1, rows);
            }
        }
        let mut files: Vec<_> = dir.files.iter().collect();
        files.sort_by(|a, b| by_name(&a.0, &b.0));
        for (name, counts, status) in files {
            rows.push(Row {
                checkout: self.checkout,
                path: path.join(name),
                label: name.clone(),
                depth,
                kind: RowKind::File {
                    counts: *counts,
                    status: *status,
                },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use trama_runtime::Side;

    use super::*;

    fn project(name: &str, paths: &[&str]) -> ProjectDiff {
        ProjectDiff {
            checkout: CheckoutId::new(),
            name: name.to_owned(),
            root: PathBuf::from("/tmp").join(name),
            branch: None,
            changes: Ok(paths
                .iter()
                .map(|path| {
                    trama_runtime::file_diff(
                        PathBuf::from(path),
                        Side::Text("a\n".into()),
                        Side::Text("a\nb\n".into()),
                    )
                })
                .collect()),
        }
    }

    fn labels(rows: &[Row]) -> Vec<(usize, &str)> {
        rows.iter()
            .map(|row| (row.depth, row.label.as_str()))
            .collect()
    }

    #[test]
    fn folders_come_first_and_single_folder_chains_fold() {
        let only = project(
            "app",
            &["README.md", "src/ui/view.rs", "src/ui/b.rs", "Cargo.toml"],
        );
        let rows = rows(&[&only], &HashSet::new());
        assert_eq!(
            labels(&rows),
            [
                (0, "src/ui"),
                (1, "b.rs"),
                (1, "view.rs"),
                (0, "Cargo.toml"),
                (0, "README.md"),
            ]
        );
        assert_eq!(
            rows[1].kind,
            RowKind::File {
                counts: LineCounts {
                    added: 1,
                    deleted: 0
                },
                status: FileStatus::Modified
            }
        );
    }

    #[test]
    fn a_collapsed_folder_hides_its_rows() {
        let only = project("app", &["src/a.rs", "src/b.rs", "x.rs"]);
        let collapsed = HashSet::from([(only.checkout, PathBuf::from("src"))]);
        let rows = rows(&[&only], &collapsed);
        assert_eq!(labels(&rows), [(0, "src"), (0, "x.rs")]);
        assert_eq!(
            rows[0].kind,
            RowKind::Dir {
                expanded: false,
                counts: LineCounts {
                    added: 2,
                    deleted: 0
                }
            }
        );
    }

    #[test]
    fn each_project_starts_with_its_name_when_there_are_several() {
        let (app, api) = (project("app", &["a.rs"]), project("api", &["b.rs"]));
        let rows = rows(&[&app, &api], &HashSet::new());
        assert_eq!(
            labels(&rows),
            [(0, "app"), (1, "a.rs"), (0, "api"), (1, "b.rs")]
        );
        assert_eq!(rows[2].kind, RowKind::Project);
    }
}
