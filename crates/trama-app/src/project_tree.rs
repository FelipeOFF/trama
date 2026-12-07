//! The file tree of the Project panel (L153), apart from GPUI: what the panel reads from the disk
//! and the rows it shows, as the reference's project panel.
//!
//! Folders come before files, each in alphabetical order without regard to case, and hidden files
//! show. A chain of folders with a single child folder each shows in one row, as `.omc/state`
//! (Zed's "Fold Directory"). Only the folders the rows show are read: the root's children, the
//! children of the open folders, and one level more, to fold the chains. Directory links stay
//! as leaves of the checkout tree. The `.git` folder and
//! macOS's `.DS_Store` stay out, as in Zed's default `file_scan_exclusions`, and the checkout's
//! `.trama` folder too when the setting `project_panel.hide_trama_dir` asks (L154).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The names the tree leaves out.
const EXCLUDED: [&str; 2] = [".git", ".DS_Store"];
/// The checkout's folder of the Trama, which the setting `project_panel.hide_trama_dir` hides.
pub const TRAMA_DIR: &str = ".trama";
/// The longest chain of single folders folded into a row.
const MAX_FOLD: usize = 64;

/// A child of a folder: its name and whether it is a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    pub name: String,
    pub is_dir: bool,
}

/// The folders read from the disk, by path relative to the root, each with its sorted children.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    dirs: HashMap<PathBuf, Vec<Child>>,
}

impl Listing {
    /// Whether the root holds nothing the tree shows.
    pub fn is_empty(&self) -> bool {
        self.children(Path::new("")).is_empty()
    }

    fn children(&self, dir: &Path) -> &[Child] {
        self.dirs.get(dir).map_or(&[], Vec::as_slice)
    }

    /// The folder the row of `dir` stands for: the last of the chain of single child folders,
    /// which stops at a folder the person unfolded.
    fn folded(&self, dir: &Path, unfolded: &BTreeSet<PathBuf>) -> PathBuf {
        let mut dir = dir.to_path_buf();
        for _ in 0..MAX_FOLD {
            match self.children(&dir) {
                [only] if only.is_dir && !unfolded.contains(&dir) => dir.push(&only.name),
                _ => break,
            }
        }
        dir
    }

    /// Whether the folder holds a single folder and nothing else, so its row can fold it.
    pub fn can_fold(&self, dir: &Path) -> bool {
        matches!(self.children(dir), [only] if only.is_dir)
    }
}

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// The checkout itself, at the top.
    Root {
        expanded: bool,
    },
    Dir {
        expanded: bool,
    },
    File,
}

impl RowKind {
    /// Whether the row is a folder, the root included.
    pub const fn is_dir(self) -> bool {
        !matches!(self, Self::File)
    }

    /// Whether the row is an open folder.
    pub const fn is_expanded(self) -> bool {
        matches!(
            self,
            Self::Root { expanded: true } | Self::Dir { expanded: true }
        )
    }
}

/// A row of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The path relative to the root; empty for the root, and the last folder of a folded chain.
    pub path: PathBuf,
    /// The first directory of a folded row, if it spans more than one.
    pub(crate) fold_start: Option<PathBuf>,
    /// The name shown: the checkout's for the root, and the chain's names joined by `/` for a
    /// folded row.
    pub label: String,
    /// How deep the row is: 0 for the root, 1 for its children.
    pub depth: usize,
    pub kind: RowKind,
}

/// What the tree shows of the disk.
///
/// The open folders (the root is the empty path), the folders the person unfolded ("Unfold
/// Directory"), which end a folded row, and whether the checkout's `.trama` folder is hidden.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub expanded: BTreeSet<PathBuf>,
    pub unfolded: BTreeSet<PathBuf>,
    pub hide_trama: bool,
}

/// Reads the folders the rows show, from the root, with the open folders of the view. `None`
/// when the root is not a folder on the disk.
pub fn scan(root: &Path, view: &View, cancelled: &AtomicBool) -> Option<Listing> {
    if cancelled.load(Ordering::Relaxed) || !root.is_dir() {
        return None;
    }
    let mut listing = Listing::default();
    read(root, Path::new(""), &mut listing, cancelled);
    if view.hide_trama
        && let Some(children) = listing.dirs.get_mut(Path::new(""))
    {
        children.retain(|child| child.name != TRAMA_DIR);
    }
    if view.expanded.contains(Path::new("")) {
        visit(root, Path::new(""), view, &mut listing, 0, cancelled);
    }
    Some(listing)
}

/// Reads the children of every child folder of `dir`, and the chains they fold, and goes into the
/// open ones.
fn visit(
    root: &Path,
    dir: &Path,
    view: &View,
    listing: &mut Listing,
    depth: usize,
    cancelled: &AtomicBool,
) {
    if depth > MAX_FOLD * 4 {
        return;
    }
    let folders: Vec<PathBuf> = listing
        .children(dir)
        .iter()
        .filter(|child| child.is_dir)
        .map(|child| dir.join(&child.name))
        .collect();
    for folder in folders {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let last = read_chain(root, folder, &view.unfolded, listing, cancelled);
        if view.expanded.contains(&last) {
            visit(root, &last, view, listing, depth + 1, cancelled);
        }
    }
}

fn read_chain(
    root: &Path,
    mut dir: PathBuf,
    unfolded: &BTreeSet<PathBuf>,
    listing: &mut Listing,
    cancelled: &AtomicBool,
) -> PathBuf {
    for _ in 0..MAX_FOLD {
        read(root, &dir, listing, cancelled);
        match listing.children(&dir) {
            [only] if only.is_dir && !unfolded.contains(&dir) => dir.push(&only.name),
            _ => return dir,
        }
    }
    read(root, &dir, listing, cancelled);
    dir
}

/// Reads the children of a folder, once, sorted as the tree shows them. A folder that cannot be
/// read shows empty.
fn read(root: &Path, dir: &Path, listing: &mut Listing, cancelled: &AtomicBool) {
    if cancelled.load(Ordering::Relaxed) {
        return;
    }
    let mut children: Vec<_> = std::fs::read_dir(root.join(dir))
        .into_iter()
        .flatten()
        .flatten()
        .take_while(|_| !cancelled.load(Ordering::Relaxed))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if EXCLUDED.contains(&name.as_str()) {
                return None;
            }
            Some(Child {
                is_dir: entry.file_type().is_ok_and(|kind| kind.is_dir()),
                name,
            })
        })
        .collect();
    children
        .sort_by_cached_key(|child| (!child.is_dir, child.name.to_lowercase(), child.name.clone()));
    listing.dirs.insert(dir.to_path_buf(), children);
}

/// The rows of the tree: the root, named `name`, and below it the children of the open folders.
pub fn rows(listing: &Listing, name: &str, view: &View) -> Vec<Row> {
    let root_open = view.expanded.contains(Path::new(""));
    let mut rows = vec![Row {
        path: PathBuf::new(),
        fold_start: None,
        label: name.to_owned(),
        depth: 0,
        kind: RowKind::Root {
            expanded: root_open,
        },
    }];
    if root_open {
        push_children(listing, Path::new(""), 1, view, &mut rows);
    }
    rows
}

fn push_children(listing: &Listing, dir: &Path, depth: usize, view: &View, rows: &mut Vec<Row>) {
    for child in listing.children(dir) {
        let path = dir.join(&child.name);
        if !child.is_dir {
            rows.push(Row {
                path,
                fold_start: None,
                label: child.name.clone(),
                depth,
                kind: RowKind::File,
            });
            continue;
        }
        let last = listing.folded(&path, &view.unfolded);
        let label = last
            .strip_prefix(dir)
            .unwrap_or(&last)
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let open = view.expanded.contains(&last);
        rows.push(Row {
            fold_start: (path != last).then_some(path),
            path: last.clone(),
            label,
            depth,
            kind: RowKind::Dir { expanded: open },
        });
        if open && depth < MAX_FOLD * 4 {
            push_children(listing, &last, depth + 1, view, rows);
        }
    }
}
