//! The text of a file open in the file pane (#202), shared by every tab that shows it, and its
//! life on the disk.
//!
//! - **Saving (L139).** Each edit goes to the disk of the checkout right away, as `JetBrains`'
//!   editors do: no ⌘S and no modified marker. A write that finds the file changed since the
//!   editor last saw it merges first.
//! - **Reloading (L148).** A watcher on the file's folder reloads the text when the file changes
//!   on the disk, editing only the lines that changed, so the caret and the scroll stay. An edit
//!   of the person not saved yet is joined with the disk's line by line ([`line_merge`]), with the
//!   version the editor loaded as the base; where both changed the same lines, the disk's stays,
//!   and "Restore my edit" puts the person's back.
//! - **Deleted and read-only (L160, L161).** A file deleted on the disk, or replaced by a folder,
//!   keeps its last contents, as the reference's; an edit there is refused, and a file that comes
//!   back on the path takes its place. One the person cannot write, or that the edit tools would
//!   not write, stays read-only.
//!
//! [`line_merge`]: crate::line_merge

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, AsyncApp, Context, Entity, Global, Task, WeakEntity};
use language::Buffer;
use tokio::sync::oneshot;

use crate::file_disk::{DiskText, FileDisk, FileProblem, Saved, normalized};
use crate::line_merge;
use crate::turn_files::TurnFiles;

/// The open documents, by the file's path, so the tabs of one file share its text.
#[derive(Default)]
struct Documents(HashMap<PathBuf, WeakEntity<FileDocument>>);

impl Global for Documents {}

/// Gives the editor's queued writes a chance to reach disk before a prompt captures it.
#[allow(
    clippy::future_not_send,
    reason = "AsyncApp is not Send; the future runs on the GPUI foreground executor"
)]
pub(crate) async fn flush_saves(roots: &[PathBuf], cx: &mut AsyncApp) {
    let documents = cx.update(|cx| {
        cx.try_global::<Documents>()
            .into_iter()
            .flat_map(|documents| documents.0.values())
            .filter_map(WeakEntity::upgrade)
            .filter(|document| {
                let disk = &document.read(cx).disk;
                roots.iter().any(|root| disk.root.starts_with(root))
            })
            .collect::<Vec<_>>()
    });
    for document in documents {
        while let Some(idle) = document.update(cx, |document, cx| {
            if document.pauses == 0 {
                document.prepare_close(cx)
            } else {
                Some(document.on_idle())
            }
        }) {
            idle.await.ok();
        }
    }
}

/// An entry mutation waits for the affected documents' current I/O. The buffers can still be
/// edited while the tree works, and they save against the resulting path after it finishes.
#[derive(Default)]
pub(crate) struct PausedDocuments {
    documents: Vec<Entity<FileDocument>>,
    idle: Vec<oneshot::Receiver<()>>,
}

impl PausedDocuments {
    pub(crate) fn under(root: &Path, path: &Path, cx: &mut App) -> Self {
        let documents: Vec<_> = cx
            .default_global::<Documents>()
            .0
            .values()
            .filter_map(WeakEntity::upgrade)
            .collect();
        let mut paused = Self::default();
        for document in documents {
            let disk = &document.read(cx).disk;
            if disk.path.starts_with(path) && crate::project_panel::same_folder(&disk.root, root) {
                document.update(cx, |document, _| {
                    document.pauses += 1;
                    paused.idle.extend(document.wait_for_io());
                });
                paused.documents.push(document);
            }
        }
        paused
    }

    pub(crate) async fn wait(&mut self) {
        for idle in self.idle.drain(..) {
            idle.await.ok();
        }
    }

    pub(crate) fn rename(&self, from: &Path, to: &Path, cx: &mut App) {
        for document in &self.documents {
            document.update(cx, |document, cx| {
                if let Ok(rest) = document.disk.path.strip_prefix(from) {
                    document.move_to(&to.join(rest), cx);
                }
            });
        }
    }

    pub(crate) fn resume(self, cx: &mut App) {
        for document in self.documents {
            document.update(cx, |document, cx| {
                document.pauses -= 1;
                if document.pauses == 0 {
                    if let Some(pending) = &mut document.pending {
                        pending.check = true;
                        pending.save = true;
                    } else {
                        document.start_check(true, cx);
                    }
                }
            });
        }
    }
}

/// The person's lines that the disk's replaced, for "Restore my edit".
#[derive(Debug, Clone)]
struct Overlap {
    /// The text the merge showed.
    shown: String,
    /// The same text with the person's lines where both changed.
    restored: String,
}

/// Requests that arrived while the current disk operation was running.
#[derive(Default)]
struct Pending {
    check: bool,
    save: bool,
}

/// The shared text of an open file and its state on the disk.
pub struct FileDocument {
    disk: FileDisk,
    target: PathBuf,
    buffer: Entity<Buffer>,
    /// The text the disk had when the editor last read or wrote it: the merge's base.
    base: String,
    writable: bool,
    problem: Option<FileProblem>,
    overlap: Option<Overlap>,
    refused: bool,
    save_failed: bool,
    pending: Option<Pending>,
    pauses: usize,
    idle: Vec<oneshot::Sender<()>>,
    watcher: Option<(notify::RecommendedWatcher, Task<()>)>,
    /// Where the person's saves are recorded as hers, line by line (#209); none until a tab of a
    /// thread opens the file.
    authorship: Option<TurnFiles>,
    _edits: gpui::Subscription,
}

impl std::fmt::Debug for FileDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDocument")
            .field("path", &self.disk.path)
            .field("writable", &self.writable)
            .field("problem", &self.problem)
            .finish_non_exhaustive()
    }
}

impl FileDocument {
    /// The document of the file: the one already open, or a new one over the text just read.
    pub(crate) fn open(
        disk: FileDisk,
        initial: DiskText,
        make_buffer: impl FnOnce(String, &mut App) -> Entity<Buffer>,
        cx: &mut App,
    ) -> Entity<Self> {
        let key = disk.root.join(&disk.path);
        if let Some(open) = cx
            .try_global::<Documents>()
            .and_then(|documents| documents.0.get(&key))
            .and_then(WeakEntity::upgrade)
        {
            return open;
        }
        let buffer = make_buffer(normalized(&initial.raw).into_owned(), cx);
        let document = cx.new(|cx| Self::new(disk, buffer, initial, cx));
        let documents = cx.default_global::<Documents>();
        documents
            .0
            .retain(|_, document| document.upgrade().is_some());
        documents.0.insert(key, document.downgrade());
        document.update(cx, |this, cx| this.check(cx));
        document
    }

    fn new(
        disk: FileDisk,
        buffer: Entity<Buffer>,
        initial: DiskText,
        cx: &mut Context<Self>,
    ) -> Self {
        let edits = cx.subscribe(&buffer, |this, _, event: &language::BufferEvent, cx| {
            if matches!(event, language::BufferEvent::Edited { .. }) {
                this.save(cx);
            }
        });
        if !initial.writable {
            buffer.update(cx, |buffer, cx| {
                buffer.set_capability(language::Capability::ReadOnly, cx);
            });
        }
        let watched = watch(&disk.root.join(&disk.path), &initial.real, cx);
        Self {
            disk,
            target: initial.real,
            buffer,
            base: initial.raw,
            writable: initial.writable,
            problem: None,
            overlap: None,
            refused: false,
            save_failed: false,
            pending: None,
            pauses: 0,
            idle: Vec::new(),
            watcher: watched,
            authorship: None,
            _edits: edits,
        }
    }

    /// Where the person's saves are recorded, from now on (#209).
    pub(crate) fn set_authorship(&mut self, files: TurnFiles) {
        self.authorship = Some(files);
    }

    pub const fn buffer(&self) -> &Entity<Buffer> {
        &self.buffer
    }

    /// Whether the person can edit the file.
    pub const fn writable(&self) -> bool {
        self.writable && self.problem.is_none()
    }

    pub(crate) const fn read_only(&self) -> bool {
        !self.writable
    }

    pub(crate) const fn problem(&self) -> Option<FileProblem> {
        self.problem
    }

    /// Whether the file was deleted or replaced by a folder: the tab keeps its last contents
    /// (L160).
    pub const fn deleted(&self) -> bool {
        matches!(
            self.problem,
            Some(FileProblem::Deleted | FileProblem::Folder)
        )
    }

    /// Whether the person tried to edit the file after it was deleted (L160).
    pub const fn refused(&self) -> bool {
        self.refused
    }

    pub(crate) const fn save_failed(&self) -> bool {
        self.save_failed
    }

    /// Whether the last reload replaced lines the person had changed, which "Restore my edit"
    /// puts back.
    pub const fn overlapped(&self) -> bool {
        self.overlap.is_some()
    }

    fn wait_for_io(&mut self) -> Option<oneshot::Receiver<()>> {
        self.pending.as_ref()?;
        Some(self.on_idle())
    }

    fn on_idle(&mut self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        self.idle.push(sender);
        receiver
    }

    pub(crate) fn prepare_close(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<oneshot::Receiver<()>> {
        if self.pending.is_none() && !self.save_failed {
            self.save(cx);
        }
        self.wait_for_io()
    }

    pub(crate) fn can_close(&self, cx: &App) -> bool {
        self.overlap.is_none()
            && !self.save_failed
            && self.buffer.read(cx).text() == normalized(&self.base)
    }

    /// The file moved to `path` in the same checkout, renamed in the Project panel (#203): the
    /// document follows it, so its tabs keep the text, the caret and the history.
    pub(crate) fn move_to(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.disk.path == path {
            return;
        }
        let old = self.disk.root.join(&self.disk.path);
        let new = self.disk.root.join(path);
        self.disk.path = path.to_path_buf();
        let target = new.canonicalize().unwrap_or_else(|_| new.clone());
        self.watcher = watch(&new, &target, cx);
        self.target = target;
        let document = cx.entity().downgrade();
        let documents = cx.default_global::<Documents>();
        if documents
            .0
            .get(&old)
            .is_some_and(|open| open.entity_id() == document.entity_id())
        {
            documents.0.remove(&old);
        }
        documents.0.insert(new, document);
        self.check(cx);
    }

    /// Reads the disk again, as when the watcher fires: the Project panel deleted the file.
    pub(crate) fn recheck(&mut self, cx: &mut Context<Self>) {
        self.check(cx);
    }

    /// Reads the disk after the watcher fired, once a save is done.
    fn check(&mut self, cx: &Context<Self>) {
        if self.pauses != 0 {
            return;
        }
        if let Some(pending) = &mut self.pending {
            pending.check = true;
        } else {
            self.start_check(false, cx);
        }
    }

    fn start_check(&mut self, save_pending: bool, cx: &Context<Self>) {
        self.pending = Some(Pending {
            check: false,
            save: save_pending,
        });
        let disk = self.disk_at_base();
        let read = cx.background_spawn(async move { disk.read() });
        let document = cx.entity();
        cx.spawn(async move |_, cx| {
            let found = read.await;
            document.update(cx, |this, cx| {
                this.found(found, cx);
                this.settle(!this.save_failed, cx);
            });
        })
        .detach();
    }

    /// The person's text goes to the disk, unless it already is there.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.pauses != 0 || !self.writable() {
            return;
        }
        if let Some(pending) = &mut self.pending {
            pending.save = true;
            return;
        }
        let text = self.buffer.read(cx).text();
        if text == normalized(&self.base) {
            self.show_save_failure(false, cx);
            return;
        }
        self.pending = Some(Pending::default());
        let (disk, base) = (self.disk_at_base(), self.base.clone());
        let saving = base.clone();
        let write = cx.background_spawn(async move { disk.save(&saving, text) });
        // Finishing the queue must not depend on any tab still being open.
        let document = cx.entity();
        cx.spawn(async move |_, cx| {
            let saved = write.await;
            document.update(cx, |this, cx| {
                let failed = matches!(saved, Saved::Failed(_));
                match saved {
                    Saved::Written(text) => {
                        if let Some(files) = &this.authorship {
                            let path = this.disk.root.join(&this.disk.path);
                            files.record_person_write(path, Some(base.clone()), text.clone());
                        }
                        this.base = text;
                    }
                    Saved::Changed(found) => this.found(found, cx),
                    Saved::Failed(error) => {
                        tracing::warn!(%error, path = %this.disk.path.display(), "the file was not saved");
                    }
                }
                this.show_save_failure(failed, cx);
                this.settle(!failed, cx);
            });
        })
        .detach();
    }

    /// After a save or a read: the one that waited runs.
    fn settle(&mut self, save_again: bool, cx: &mut Context<Self>) {
        let pending = self.pending.take().unwrap_or_default();
        for idle in self.idle.drain(..) {
            idle.send(()).ok();
        }
        if self.pauses != 0 {
            return;
        }
        if pending.check {
            self.start_check(pending.save, cx);
        } else if pending.save || save_again {
            self.save(cx);
        }
    }

    fn disk_at_base(&self) -> FileDisk {
        let mut disk = self.disk.clone();
        // The editor may have saved more than the limit for opening a new file.
        disk.limit = disk.limit.max(self.base.len() as u64);
        disk
    }

    fn show_save_failure(&mut self, failed: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.save_failed, failed) != failed {
            cx.notify();
        }
    }

    /// What the disk has now: nothing to do when it is what the editor last saw; else the
    /// person's unsaved lines merge into it.
    fn found(&mut self, found: Result<DiskText, FileProblem>, cx: &mut Context<Self>) {
        let disk = match found {
            Ok(disk) => disk,
            Err(problem) => {
                if self.problem.replace(problem) != Some(problem) {
                    self.refused &= self.deleted();
                    self.update_capability(cx);
                    cx.notify();
                }
                return;
            }
        };
        self.refused = false;
        if self.target != disk.real {
            self.watcher = watch(&self.disk.root.join(&self.disk.path), &disk.real, cx);
            self.target.clone_from(&disk.real);
            self.check(cx);
        }
        let revived = self.problem.take().is_some();
        let permissions_changed =
            std::mem::replace(&mut self.writable, disk.writable) != disk.writable;
        if revived || permissions_changed {
            self.update_capability(cx);
            cx.notify();
        }
        if disk.raw == self.base {
            return;
        }
        let base = normalized(&self.base);
        let disk_text = normalized(&disk.raw);
        if disk_text == base {
            self.base = disk.raw;
            return;
        }
        let mine = self.buffer.read(cx).text();
        let merged = if mine == base {
            line_merge::Merged {
                text: disk_text.into_owned(),
                restored: None,
            }
        } else {
            line_merge::merge(&base, &mine, &disk_text)
        };
        self.base = disk.raw;
        if let Some(mut restored) = merged.restored {
            if let Some(previous) = self.overlap.take() {
                let pending = previous.reapply(&merged.text);
                restored = line_merge::merge(&merged.text, &pending, &restored).text;
            }
            self.overlap = Some(Overlap {
                shown: merged.text.clone(),
                restored,
            });
        }
        replace_text(&self.buffer, &merged.text, cx);
        cx.notify();
    }

    fn update_capability(&self, cx: &mut Context<Self>) {
        let capability = if self.writable() {
            language::Capability::ReadWrite
        } else {
            language::Capability::ReadOnly
        };
        self.buffer
            .update(cx, |buffer, cx| buffer.set_capability(capability, cx));
    }

    /// "Restore my edit": the person's lines that the disk's replaced go back, keeping what the
    /// person typed since.
    pub fn restore(&mut self, cx: &mut Context<Self>) {
        if !self.writable() {
            return;
        }
        let Some(overlap) = self.overlap.take() else {
            return;
        };
        let now = self.buffer.read(cx).text();
        let restored = overlap.reapply(&now);
        replace_text(&self.buffer, &restored, cx);
        cx.notify();
    }

    /// Reports an attempted edit while the buffer is frozen after deletion.
    pub(crate) fn refuse_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let deleted = self.deleted();
        if deleted && !std::mem::replace(&mut self.refused, true) {
            cx.notify();
        }
        deleted
    }

    /// Hides the error of a refused edit.
    pub fn dismiss_refusal(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.refused) {
            cx.notify();
        }
    }

    /// Hides the notice of the overlap, leaving the disk's lines.
    pub fn dismiss_overlap(&mut self, cx: &mut Context<Self>) {
        if self.overlap.take().is_some() {
            cx.notify();
        }
    }
}

impl Overlap {
    fn reapply(&self, text: &str) -> String {
        line_merge::merge(&self.shown, text, &self.restored).text
    }
}

/// Watches both the tab's path and the resolved target, including atomic replacements.
fn watch(
    path: &Path,
    target: &Path,
    cx: &Context<FileDocument>,
) -> Option<(notify::RecommendedWatcher, Task<()>)> {
    let observed = [path.to_path_buf(), target.to_path_buf()];
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let handler = move |event: notify::Result<notify::Event>| {
        let ours = event.is_ok_and(|event| {
            event
                .paths
                .iter()
                .any(|changed| observed.iter().any(|file| file.starts_with(changed)))
        });
        if ours {
            sender.send(()).ok();
        }
    };
    let mut watcher = notify::recommended_watcher(handler)
        .inspect_err(|error| tracing::warn!(%error, "the file watcher could not start"))
        .ok()?;
    let folder = path.parent()?;
    watch_folder(&mut watcher, folder);
    if let Some(other) = target.parent().filter(|other| *other != folder) {
        watch_folder(&mut watcher, other);
    }
    let task = cx.spawn(async move |this, cx| {
        while receiver.recv().await.is_some() {
            while receiver.try_recv().is_ok() {}
            if this.update(cx, |this, cx| this.check(cx)).is_err() {
                break;
            }
        }
    });
    Some((watcher, task))
}

fn watch_folder(watcher: &mut impl notify::Watcher, folder: &Path) {
    if let Err(error) = watcher.watch(folder, notify::RecursiveMode::NonRecursive) {
        tracing::warn!(%error, folder = %folder.display(), "the file's folder is not watched");
    }
}

/// Applies localized edits so anchors in the unchanged text survive a reload.
fn replace_text(buffer: &Entity<Buffer>, new: &str, cx: &mut App) {
    buffer.update(cx, |buffer, cx| {
        let old = buffer.text();
        if old != new {
            buffer.edit(language::text_diff(&old, new), None, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[gpui::test]
    #[expect(
        clippy::future_not_send,
        reason = "GPUI drives this future on the UI thread"
    )]
    async fn sending_waits_for_an_edit_queued_while_a_file_operation_is_in_progress(
        cx: &mut gpui::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("notes.txt");
        std::fs::write(&path, "before").unwrap();
        let disk = FileDisk {
            root: root.clone(),
            path: "notes.txt".into(),
            workspace: None,
            limit: 1024,
        };
        let initial = disk.read().unwrap();
        let document = cx.update(|cx| {
            FileDocument::open(
                disk,
                initial,
                |text, cx| cx.new(|cx| Buffer::local(text, cx)),
                cx,
            )
        });
        // This test drives the file explicitly on GPUI's deterministic scheduler.
        drop(document.update(cx, |document, _| document.watcher.take()));
        let buffer = document.read_with(cx, |document, _| document.buffer().clone());
        let mut paused = cx.update(|cx| PausedDocuments::under(&root, Path::new(""), cx));
        paused.wait().await;
        cx.update(|cx| replace_text(&buffer, "edited", cx));
        let (done, mut completion) = oneshot::channel();
        let saved = path.clone();
        let flush = cx.spawn(|mut cx| async move {
            flush_saves(&[root], &mut cx).await;
            done.send(std::fs::read_to_string(saved).unwrap()).unwrap();
        });

        cx.run_until_parked();
        assert_eq!(
            completion.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "before");

        cx.update(|cx| paused.resume(cx));
        assert_eq!(completion.await.unwrap(), "edited");
        flush.await;
    }
}
