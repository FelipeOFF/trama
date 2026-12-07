//! The text of a file open in the file pane (#202), shared by every tab that shows it, and its
//! life on the disk.
//!
//! - **Saving (L139).** Each edit goes to the disk of the checkout right away, as `JetBrains`'
//!   editors do: no ⌘S and no modified marker. A write that finds the file changed since the
//!   editor last saw it merges first, so it never overwrites what someone else wrote.
//! - **Reloading (L148).** A watcher on the file's folder reloads the text when the file changes
//!   on the disk, editing only the lines that changed, so the caret and the scroll stay. An edit
//!   of the person not saved yet is joined with the disk's line by line ([`line_merge`]), with the
//!   version the editor loaded as the base; where both changed the same lines, the disk's stays,
//!   and "Restore my edit" puts the person's back.
//! - **Gone and read-only.** A file deleted on the disk shows the reference's "no longer
//!   available" state until it comes back; one the person cannot write, or that the edit tools
//!   would not write, stays read-only.
//!
//! [`line_merge`]: crate::line_merge

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Context, Entity, Global, Task, WeakEntity};
use language::Buffer;

use crate::line_merge;

/// What the disk had for the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnDisk {
    Text(String),
    /// The file is gone, or is no longer a file the editor can show.
    Gone,
}

/// What a save found.
#[derive(Debug)]
enum Saved {
    /// The text is on the disk.
    Written(String),
    /// The disk changed since the editor last saw it: merge before writing.
    Changed(OnDisk),
    Failed(String),
}

/// The open documents, by the file's path, so the tabs of one file share its text.
#[derive(Default)]
struct Documents(HashMap<PathBuf, WeakEntity<FileDocument>>);

impl Global for Documents {}

/// What runs once a save or a read of the disk ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Queued {
    Nothing,
    /// The text changed again.
    Save,
    /// The watcher fired again; the read saves what is left after it.
    Check,
}

/// The person's lines that the disk's replaced, for "Restore my edit".
#[derive(Debug, Clone)]
struct Overlap {
    /// The text the merge showed.
    shown: String,
    /// The same text with the person's lines where both changed.
    restored: String,
}

/// The shared text of an open file and its state on the disk.
pub struct FileDocument {
    root: PathBuf,
    path: PathBuf,
    buffer: Entity<Buffer>,
    /// The text the disk had when the editor last read or wrote it: the merge's base.
    base: String,
    writable: bool,
    gone: bool,
    overlap: Option<Overlap>,
    /// A save on its way to the disk.
    saving: Option<Task<()>>,
    /// A read of the disk after the watcher fired.
    checking: Option<Task<()>>,
    /// What waits for the save or the read to end.
    queued: Queued,
    _watch: Option<(notify::RecommendedWatcher, Task<()>)>,
    _edits: gpui::Subscription,
}

impl std::fmt::Debug for FileDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDocument")
            .field("path", &self.path)
            .field("writable", &self.writable)
            .field("gone", &self.gone)
            .finish_non_exhaustive()
    }
}

impl FileDocument {
    /// The document of the file: the one already open, or a new one over the text just read.
    pub fn open(
        root: &Path,
        path: &Path,
        text: String,
        writable: bool,
        make_buffer: impl FnOnce(String, &mut App) -> Entity<Buffer>,
        cx: &mut App,
    ) -> Entity<Self> {
        let key = root.join(path);
        if let Some(open) = cx
            .try_global::<Documents>()
            .and_then(|documents| documents.0.get(&key))
            .and_then(WeakEntity::upgrade)
        {
            return open;
        }
        let buffer = make_buffer(text.clone(), cx);
        let document = cx.new(|cx| Self::new(root, path, buffer, text, writable, cx));
        let documents = cx.default_global::<Documents>();
        documents
            .0
            .retain(|_, document| document.upgrade().is_some());
        documents.0.insert(key, document.downgrade());
        document
    }

    fn new(
        root: &Path,
        path: &Path,
        buffer: Entity<Buffer>,
        base: String,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let edits = cx.subscribe(&buffer, |this, _, event: &language::BufferEvent, cx| {
            if matches!(event, language::BufferEvent::Edited { .. }) {
                this.save(cx);
            }
        });
        if !writable {
            buffer.update(cx, |buffer, cx| {
                buffer.set_capability(language::Capability::ReadOnly, cx);
            });
        }
        Self {
            root: root.to_path_buf(),
            path: path.to_path_buf(),
            buffer,
            base,
            writable,
            gone: false,
            overlap: None,
            saving: None,
            checking: None,
            queued: Queued::Nothing,
            _watch: watch(&root.join(path), cx),
            _edits: edits,
        }
    }

    pub const fn buffer(&self) -> &Entity<Buffer> {
        &self.buffer
    }

    /// Whether the person can edit the file.
    pub const fn writable(&self) -> bool {
        self.writable
    }

    /// Whether the file is gone from the disk.
    pub const fn gone(&self) -> bool {
        self.gone
    }

    /// Whether the last reload replaced lines the person had changed, which "Restore my edit"
    /// puts back.
    pub const fn overlapped(&self) -> bool {
        self.overlap.is_some()
    }

    /// Reads the disk after the watcher fired, once a save is done.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.checking.is_some() {
            self.queued = Queued::Check;
            return;
        }
        let (root, path) = (self.root.clone(), self.path.clone());
        let read = cx.background_spawn(async move { read_disk(&root, &path) });
        self.checking = Some(cx.spawn(async move |this, cx| {
            let found = read.await;
            this.update(cx, |this, cx| {
                this.checking = None;
                this.found(found, cx);
                this.settle(cx);
            })
            .ok();
        }));
    }

    /// The person's text goes to the disk, unless it already is there.
    fn save(&mut self, cx: &Context<Self>) {
        if !self.writable || self.gone {
            return;
        }
        if self.saving.is_some() || self.checking.is_some() {
            if self.queued == Queued::Nothing {
                self.queued = Queued::Save;
            }
            return;
        }
        let text = self.buffer.read(cx).text();
        if text == self.base {
            return;
        }
        let (root, path, base) = (self.root.clone(), self.path.clone(), self.base.clone());
        let write = cx.background_spawn(async move { write_disk(&root, &path, &base, text) });
        self.saving = Some(cx.spawn(async move |this, cx| {
            let saved = write.await;
            this.update(cx, |this, cx| {
                this.saving = None;
                match saved {
                    Saved::Written(text) => this.base = text,
                    Saved::Changed(found) => this.found(found, cx),
                    Saved::Failed(error) => {
                        tracing::warn!(%error, path = %this.path.display(), "the file was not saved");
                    }
                }
                this.settle(cx);
            })
            .ok();
        }));
    }

    /// After a save or a read: the one that waited runs.
    fn settle(&mut self, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.queued, Queued::Nothing) {
            Queued::Check => self.check(cx),
            Queued::Save | Queued::Nothing => self.save(cx),
        }
    }

    /// What the disk has now: nothing to do when it is what the editor last saw; else the
    /// person's unsaved lines merge into it.
    fn found(&mut self, found: OnDisk, cx: &mut Context<Self>) {
        let OnDisk::Text(disk) = found else {
            if !self.gone {
                self.gone = true;
                cx.notify();
            }
            return;
        };
        let revived = std::mem::take(&mut self.gone);
        if disk == self.base && !revived {
            return;
        }
        let mine = self.buffer.read(cx).text();
        let merged = if revived || mine == self.base {
            line_merge::Merged {
                text: disk.clone(),
                restored: None,
            }
        } else {
            line_merge::merge(&self.base, &mine, &disk)
        };
        self.base = disk;
        self.overlap = merged.restored.map(|restored| Overlap {
            shown: merged.text.clone(),
            restored,
        });
        replace_text(&self.buffer, &merged.text, cx);
        cx.notify();
    }

    /// "Restore my edit": the person's lines that the disk's replaced go back, keeping what the
    /// person typed since.
    pub fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(overlap) = self.overlap.take() else {
            return;
        };
        let now = self.buffer.read(cx).text();
        let restored = line_merge::merge(&overlap.shown, &now, &overlap.restored).text;
        replace_text(&self.buffer, &restored, cx);
        cx.notify();
    }

    /// Hides the notice of the overlap, leaving the disk's lines.
    pub fn dismiss_overlap(&mut self, cx: &mut Context<Self>) {
        if self.overlap.take().is_some() {
            cx.notify();
        }
    }
}

/// Watches the file's folder, which also sees the file replaced by a rename or deleted.
fn watch(
    full: &Path,
    cx: &Context<FileDocument>,
) -> Option<(notify::RecommendedWatcher, Task<()>)> {
    use notify::Watcher as _;
    let name: OsString = full.file_name()?.to_owned();
    let folder = full.parent()?.to_path_buf();
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let handler = move |event: notify::Result<notify::Event>| {
        let ours = event.is_ok_and(|event| {
            event
                .paths
                .iter()
                .any(|path| path.file_name() == Some(name.as_os_str()))
        });
        if ours {
            sender.send(()).ok();
        }
    };
    let mut watcher = notify::recommended_watcher(handler)
        .inspect_err(|error| tracing::warn!(%error, "the file watcher could not start"))
        .ok()?;
    watcher
        .watch(&folder, notify::RecursiveMode::NonRecursive)
        .inspect_err(|error| {
            tracing::warn!(%error, folder = %folder.display(), "the file's folder is not watched");
        })
        .ok()?;
    let task = cx.spawn(async move |this, cx| {
        while receiver.recv().await.is_some() {
            while receiver.try_recv().is_ok() {}
            if this.update(cx, FileDocument::check).is_err() {
                break;
            }
        }
    });
    Some((watcher, task))
}

/// Puts the text in the buffer editing only the lines that changed, so the anchors of the others
/// (the caret, the scroll) stay where they were.
fn replace_text(buffer: &Entity<Buffer>, new: &str, cx: &mut App) {
    buffer.update(cx, |buffer, cx| {
        let old = buffer.text();
        if old == new {
            return;
        }
        let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
        let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
        let offsets = |lines: &[&str]| {
            let mut at = 0;
            let mut offsets = vec![0];
            for line in lines {
                at += line.len();
                offsets.push(at);
            }
            offsets
        };
        let (old_at, new_at) = (offsets(&old_lines), offsets(&new_lines));
        let edits: Vec<_> =
            similar::capture_diff_slices(similar::Algorithm::Myers, &old_lines, &new_lines)
                .into_iter()
                .filter(|op| !matches!(op, similar::DiffOp::Equal { .. }))
                .map(|op| {
                    let (from, to) = (op.old_range(), op.new_range());
                    (
                        old_at[from.start]..old_at[from.end],
                        new[new_at[to.start]..new_at[to.end]].to_owned(),
                    )
                })
                .collect();
        buffer.edit(edits, None, cx);
    });
}

/// Reads the file inside the checkout.
fn read_disk(root: &Path, path: &Path) -> OnDisk {
    trama_tools::path::resolve_path(root, path)
        .ok()
        .and_then(|resolved| resolved.read(&resolved.real).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map_or(OnDisk::Gone, OnDisk::Text)
}

/// Writes the text when the disk still has the base, through the edit tools' own path checks
/// and atomic replace.
fn write_disk(root: &Path, path: &Path, base: &str, text: String) -> Saved {
    let found = read_disk(root, path);
    if found != OnDisk::Text(base.to_owned()) {
        return Saved::Changed(found);
    }
    let written = trama_tools::path::writable(root, &path.to_string_lossy()).and_then(|resolved| {
        resolved
            .write(&resolved.real, text.as_bytes(), false)
            .map_err(|error| error.to_string())
    });
    match written {
        Ok(()) => Saved::Written(text),
        Err(error) => Saved::Failed(error),
    }
}

/// Whether the person can write the file: the edit tools would write it, and the system lets
/// the person open it for writing.
pub fn is_writable(root: &Path, path: &Path) -> bool {
    trama_tools::path::writable(root, &path.to_string_lossy()).is_ok_and(|resolved| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&resolved.real)
            .is_ok()
    })
}
