//! A file tab of the file pane (#200), as the reference's `OpenFile`: the bar with the path and
//! the file's tools, and the file under it, which the person edits (#202).
//!
//! The bar follows `OpenFile::render_content` of the reference (§6.3 of `m6-reference-panes.md`):
//! the path ("Go to File"), the symbol at the caret ("Show Symbol Outline"), "Read-only" for a file
//! the person cannot write, the revision selector (#205), the search, the
//! Markdown preview of a Markdown file, the comment button (#208), and "…" with the display
//! options. A text file shows in Zed's editor, colored by tree-sitter, over the text it shares with
//! the file's other tabs ([`FileDocument`]), which saves itself and reloads from the disk; a
//! Markdown file renders while the person edits it, as the composer. An image shows in a viewer
//! with zoom; the other cases as the reference's messages of §6.7.

use std::fs::File;
use std::io::{Cursor, Read as _};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use editor::{
    Editor, EditorEvent, EditorMode, MultiBuffer, MultiBufferOffset, SelectionEffects,
    ToOffset as _, scroll::Autoscroll,
};
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    ObjectFit, RenderImage, StyledText, Subscription, SvgRenderer, Task, WeakEntity, Window, img,
};
use image::{AnimationDecoder as _, ImageDecoder as _, ImageFormat, ImageReader};
use language::{
    Buffer, BufferEvent, OutlineItem, Point, ToOffset as _, language_settings::SoftWrap,
};
use theme::ActiveTheme as _;
use trama_runtime::{Settings, SettingsScope};
use ui::{ButtonLike, ContextMenu, PopoverMenu, Tooltip, prelude::*};

use crate::file_disk::{DiskText, FileDisk, FileProblem};
use crate::file_document::FileDocument;
use crate::search_menu::{SearchMenu, SearchMenuDelegate, search_rank};
use crate::style::{self, color};
use crate::thread_view::LiveMarkdown;

/// The state of a tab while its file is read, as the reference's `LoadingTab`.
pub const OPENING_FILE: &str = "Opening file";
/// A file that is not text, as the reference's worktree error.
pub const FILE_IS_BINARY: &str = "file is binary";
pub const FILE_TOO_LARGE: &str = "File too large";
/// The button of a file too large, which opens it in the system's app (L156).
pub const OPEN_IN_DEFAULT_APP: &str = "Open in Default App";
/// A file that is not there, as the reference's `FileOpenError`.
pub const FILE_UNAVAILABLE: &str =
    "The linked file or location is no longer available. It may have been moved or deleted.";
pub const FILE_READ_FAILED: &str = "Couldn't read the file.";
/// A path that names a folder, as the reference's `FileOpenError`.
pub const REPLACED_BY_FOLDER: &str = "The matching file was replaced by a folder.";
/// A link to a checkout the thread does not have, as the reference.
pub const NO_ATTACHED_WORKTREE: &str = "No attached worktree contains this file. Its worktree may have been removed, or the link copied from another thread.";
/// An image the viewer cannot draw, as the reference's `image_file`.
pub const IMAGE_UNDECODABLE: &str = "Could not decode the image";

/// The label of a file the person cannot write (#202).
pub const READ_ONLY: &str = "Read-only";

/// The notice of a reload that replaced lines the person had changed (L148), and its button,
/// which puts the person's lines back.
pub const OVERLAP_NOTICE: &str = "The disk's changes replaced your edit.";
pub const RESTORE_MY_EDIT: &str = "Restore my edit";
const SAVE_FAILED: &str = "Couldn't save the file.";
/// The tooltip of the tab of a file deleted on the disk, and the refusal of an edit in it, as the
/// reference's (L160).
pub const FILE_DELETED: &str = "This file was deleted. Showing its last contents.";
pub const EDIT_REFUSED: &str = "Couldn't edit this file because it was deleted or replaced.";
/// The button that closes the error, as the reference's error banner.
pub const DISMISS_ERROR: &str = "Dismiss Error";

/// The tooltips and labels of the bar, as the reference's.
pub const GO_TO_FILE: &str = "Go to File";
pub const SHOW_SYMBOL_OUTLINE: &str = "Show Symbol Outline";
pub const SELECT_FILE_REVISION: &str = "Select file revision";
pub const LATEST: &str = "Latest";
pub const SEARCH: &str = "Search";
pub const SHOW_MARKDOWN_SOURCE: &str = "Show Markdown Source";
pub const SHOW_MARKDOWN_PREVIEW: &str = "Show Markdown Preview";
pub const DISPLAY_OPTIONS: &str = "Display Options";
pub const SHOW_LINE_NUMBERS: &str = "Show Line Numbers";
pub const HIDE_LINE_NUMBERS: &str = "Hide Line Numbers";
pub const ENABLE_SOFT_WRAP: &str = "Enable Soft-Wrap";
pub const DISABLE_SOFT_WRAP: &str = "Disable Soft-Wrap";
pub const ZOOM_IN: &str = "Zoom In";
pub const ZOOM_OUT: &str = "Zoom Out";
pub const FIT_TO_VIEW: &str = "Fit to View";

/// The key context around the file's editor, apart from the search field's (#202).
pub const FILE_EDITOR_CONTEXT: &str = "FileEditor";

/// The key context of the search field.
pub const SEARCH_BAR_CONTEXT: &str = "FileSearchBar";

/// The setting keys of the display options' defaults.
const LINE_NUMBERS_KEY: &str = "file_pane.line_numbers";
const SOFT_WRAP_KEY: &str = "file_pane.soft_wrap";

/// The setting keys of the size limits (L156).
const MAX_TEXT_SIZE_KEY: &str = "file_pane.max_text_size";
const MAX_IMAGE_SIZE_KEY: &str = "file_pane.max_image_size";

const MAX_IMAGE_PIXELS: usize = 16 * 1024 * 1024;
const MAX_IMAGE_FRAMES: usize = 1024;

/// The zoom of the image viewer, as the reference's `PanZoom`: from half to six times the fit, by
/// steps of a quarter.
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 6.0;
const ZOOM_STEP: f32 = 1.25;

/// The image formats the viewer opens, as the reference's list, and SVG.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "pnm", "pbm", "pgm", "ppm", "tga", "dds", "bmp", "ico", "hdr",
    "exr", "qoi", "pcx", "webp", "tif", "tiff", "svg",
];

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod search_actions {
    // In the reference's `editor_search_bar` namespace, as its keymap names them.
    gpui::actions!(
        editor_search_bar,
        [
            /// Opens the search bar for finding text in the active item.
            Find,
            /// Selects the next match of the search.
            FindNext,
            /// Selects the previous match of the search.
            FindPrevious,
            /// Uses the selected text as the current search query.
            UseSelectionForFind,
        ]
    );
}
pub use search_actions::{Find, FindNext, FindPrevious, UseSelectionForFind};

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod list_actions {
    // In the reference's `editor6` namespace, as its keymap names them.
    gpui::actions!(
        editor6,
        [
            /// Indents the list item at the cursor.
            IndentListItem,
            /// Removes one indentation level from the list item at the cursor.
            OutdentListItem,
            /// Inserts a line break, continuing a Markdown list or quote.
            InsertNewline,
        ]
    );
}
pub use list_actions::{IndentListItem, InsertNewline, OutdentListItem};

#[path = "file_tab_vim.rs"]
mod vim;
pub use vim::{
    Command as VimCommand, FileVimCommand, FileVimNextMatch, FileVimPreviousMatch, FileVimSearch,
    FileVimSearchBackward, NOT_AN_EDITOR_COMMAND, VIM_COMMAND_CONTEXT, command as vim_command,
    next_match,
};

#[path = "file_tab_revision.rs"]
mod revision;

#[path = "file_tab_comments.rs"]
mod comments;

#[path = "file_tab_attribution.rs"]
mod attribution;

#[path = "file_tab_language.rs"]
mod language_install;
pub use attribution::{
    ATTRIBUTION_UNAVAILABLE, HIDE_ATTRIBUTION_HIGHLIGHTS, HOVER_DELAY as ATTRIBUTION_HOVER_DELAY,
    SHOW_ATTRIBUTION_HIGHLIGHTS, UNTITLED_THREAD, YOU,
};
pub use comments::{
    COMMENT_MODE_OFF, COMMENT_MODE_OFF_TOOLTIP, COMMENT_MODE_ON, COMMENT_MODE_ON_TOOLTIP,
    COMMENTS_HIDDEN, COMMENTS_HIDDEN_TOOLTIP, CommentMode, HIDE_COMMENTS, SHOW_COMMENTS,
};
pub use language_install::LANGUAGE_INSTALL_FAILED;
pub use revision::{
    HISTORICAL_REVISION, RECORDED_VERSION, RevisionEntry, Shown, VIEW_LATEST,
    no_version_before_last_turn, revision_menu,
};

/// What a list item moves by, as the reference's.
const LIST_INDENT: &str = "  ";

/// A path in a local checkout, or in a checkout named by an unavailable link.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileRef {
    checkout: FileCheckout,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FileCheckout {
    Local(PathBuf),
    Unattached(String),
}

impl FileRef {
    pub const fn local(root: PathBuf, path: PathBuf) -> Self {
        Self {
            checkout: FileCheckout::Local(root),
            path,
        }
    }

    pub const fn unattached(checkout: String, path: PathBuf) -> Self {
        Self {
            checkout: FileCheckout::Unattached(checkout),
            path,
        }
    }

    pub fn root(&self) -> Option<&Path> {
        match &self.checkout {
            FileCheckout::Local(root) => Some(root),
            FileCheckout::Unattached(_) => None,
        }
    }

    /// The checkout a link named that the thread does not have.
    pub fn unattached_checkout(&self) -> Option<&str> {
        match &self.checkout {
            FileCheckout::Local(_) => None,
            FileCheckout::Unattached(checkout) => Some(checkout),
        }
    }
}

/// How the file tabs show text, by default: the settings `file_pane.line_numbers` and
/// `file_pane.soft_wrap`. The "…" menu changes them in one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayOptions {
    pub line_numbers: bool,
    pub soft_wrap: bool,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self {
            line_numbers: true,
            soft_wrap: false,
        }
    }
}

impl DisplayOptions {
    /// The defaults from the instance's settings file; a file that does not hold valid settings
    /// gives the built-in defaults, with a warning in the log.
    pub fn load(file: &Path) -> Self {
        let defaults = Self::default();
        let read = Settings::load([(SettingsScope::Instance, file)]).and_then(|settings| {
            Ok((
                settings.get::<bool>(LINE_NUMBERS_KEY)?,
                settings.get::<bool>(SOFT_WRAP_KEY)?,
            ))
        });
        match read {
            Ok((line_numbers, soft_wrap)) => Self {
                line_numbers: line_numbers.unwrap_or(defaults.line_numbers),
                soft_wrap: soft_wrap.unwrap_or(defaults.soft_wrap),
            },
            Err(error) => {
                tracing::warn!(%error, "the file pane settings could not be read; using the defaults");
                defaults
            }
        }
    }
}

/// The largest files a tab opens, in bytes (L156): the settings `file_pane.max_text_size` and
/// `file_pane.max_image_size`. A larger file shows "File too large".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeLimits {
    pub text: u64,
    pub image: u64,
}

impl Default for SizeLimits {
    fn default() -> Self {
        Self {
            text: 2 * 1024 * 1024,
            image: 32 * 1024 * 1024,
        }
    }
}

impl SizeLimits {
    /// The limits from the instance's settings file; a file that does not hold valid settings
    /// gives the built-in ones, with a warning in the log.
    pub fn load(file: &Path) -> Self {
        let defaults = Self::default();
        let read = Settings::load([(SettingsScope::Instance, file)]).and_then(|settings| {
            Ok((
                settings.get::<u64>(MAX_TEXT_SIZE_KEY)?,
                settings.get::<u64>(MAX_IMAGE_SIZE_KEY)?,
            ))
        });
        match read {
            Ok((text, image)) => Self {
                text: text.unwrap_or(defaults.text),
                image: image.unwrap_or(defaults.image),
            },
            Err(error) => {
                tracing::warn!(%error, "the file size limits could not be read; using the defaults");
                defaults
            }
        }
    }
}

/// What the tab shows.
enum Content {
    Loading,
    Text {
        editor: Entity<Editor>,
        buffer: Entity<Buffer>,
        /// The text shared with the other tabs of the file, and its state on the disk (#202);
        /// none in a tab that shows the version a turn recorded (#205), which is not on the disk.
        document: Option<Entity<FileDocument>>,
        /// Whether the file is Markdown, which renders while the person edits it.
        markdown: bool,
        _events: Subscription,
        _document: Option<Subscription>,
        _vim_edits: Subscription,
    },
    Image(Arc<RenderImage>),
    /// A message of §6.7 instead of the file.
    Message(SharedString),
    /// A file above its size limit, with the button that opens it in the system's app.
    TooLarge,
}

/// What the disk gave for the file.
enum Read {
    /// The text, and whether the person can write the file.
    Text(DiskText),
    Image(Arc<RenderImage>),
    Message(&'static str),
    TooLarge,
    Failed(String),
}

/// The search of the tab: the field, the query's matches and the one selected.
struct Search {
    field: Entity<Editor>,
    matches: Vec<Range<usize>>,
    active: Option<usize>,
    _query: Subscription,
    _blur: Subscription,
}

/// The tab: its file, what it shows and its display options.
pub struct FileTab {
    file: FileRef,
    disk: Option<FileDisk>,
    content: Content,
    options: DisplayOptions,
    /// Whether a Markdown file shows rendered, as the reference opens it.
    preview: bool,
    /// The rendering of a Markdown file in its editor (#202), as the composer's.
    live: LiveMarkdown,
    /// The row the tab goes to once its text is read.
    pending_row: Option<u32>,
    search: Option<Search>,
    /// The Vim mode's search and command line (#204).
    vim: vim::FileVim,
    outline: Option<(Entity<SearchMenu<OutlineDelegate>>, Subscription)>,
    zoom: f32,
    /// Whether opening the file failed: it is gone, is a folder, or could not be read.
    failed: bool,
    focus: FocusHandle,
    load_task: Option<Task<()>>,
    /// Observes resolved keys in the file editor to dismiss Vim's messages.
    _keystrokes: Option<Subscription>,
    image_limit: u64,
    /// The file's recorded versions (#205), and the one the tab shows.
    revision: revision::Revision,
    /// The comments on the file (#208): the button's state and the cards.
    comments: comments::Comments,
    /// Who wrote each line, and whether the lines show it (#209).
    attribution: attribution::Attribution,
    /// The recommended extension of a language the app does not bring (#225).
    language_install: language_install::LanguageInstall,
    _comment_typing: Option<Subscription>,
    _comment_mode: Option<Subscription>,
}

impl std::fmt::Debug for FileTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileTab")
            .field("file", &self.file)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<DismissEvent> for FileTab {}

impl Focusable for FileTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.content {
            Content::Text { editor, .. } => editor.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl FileTab {
    /// A tab that reads the file and goes to the row, counted from zero, once it is read.
    pub fn new(
        file: FileRef,
        row: Option<u32>,
        options: DisplayOptions,
        limits: SizeLimits,
        workspace: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        comments::load_comment_mode(workspace.as_deref(), cx);
        let mut tab = Self {
            _keystrokes: Some(cx.observe_keystrokes(Self::vim_keystroke)),
            _comment_typing: Some(Self::intercept_comment_typing(cx)),
            _comment_mode: Some(Self::observe_comment_mode(cx)),
            ..Self::empty(file, options, cx)
        };
        cx.observe_global_in::<crate::vim_mode::VimMode>(window, Self::vim_mode_changed)
            .detach();
        tab.pending_row = row;
        tab.image_limit = limits.image;
        if let Some(root) = tab.file.root() {
            let disk = FileDisk {
                root: root.to_path_buf(),
                path: tab.file.path.clone(),
                workspace,
                limit: limits.text,
            };
            tab.disk = Some(disk.clone());
            tab.load(disk, limits.image, window, cx);
        } else {
            tab.content = Content::Message(NO_ATTACHED_WORKTREE.into());
            tab.failed = true;
        }
        tab
    }

    fn empty(file: FileRef, options: DisplayOptions, cx: &Context<Self>) -> Self {
        Self {
            file,
            disk: None,
            content: Content::Loading,
            options,
            preview: true,
            live: LiveMarkdown::default(),
            pending_row: None,
            search: None,
            vim: vim::FileVim::default(),
            outline: None,
            zoom: 1.0,
            failed: false,
            focus: cx.focus_handle(),
            load_task: None,
            _keystrokes: None,
            image_limit: SizeLimits::default().image,
            revision: revision::Revision::default(),
            comments: comments::Comments::default(),
            attribution: attribution::Attribution::default(),
            language_install: language_install::LanguageInstall::default(),
            _comment_typing: None,
            _comment_mode: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn pending_for_test(file: FileRef, cx: &Context<Self>) -> Self {
        Self::empty(file, DisplayOptions::default(), cx)
    }

    /// The file of the tab.
    pub const fn file(&self) -> &FileRef {
        &self.file
    }

    /// The tab's file moved to `path` in the same checkout (#203): the tab shows its new name, and
    /// its text follows the file.
    pub(crate) fn move_to(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        if let Some(disk) = &mut self.disk {
            disk.path.clone_from(&path);
        }
        self.file.path = path;
        if let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        {
            document.update(cx, |document, cx| document.move_to(&self.file.path, cx));
            self.refresh_language(window, cx);
        } else if self.is_loading()
            && let Some(disk) = self.disk.clone()
        {
            self.load(disk, self.image_limit, window, cx);
        }
        cx.notify();
    }

    fn refresh_language(&mut self, window: &Window, cx: &Context<Self>) {
        let registry = crate::languages::registry(cx);
        let path = self.file.path.clone();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let language = crate::languages::for_path(&registry, &path).await;
            this.update_in(cx, |this, window, cx| {
                this.apply_file_language(language, window, cx);
                this.install_language(window, cx);
            })
            .ok();
        }));
    }

    /// The tab's file was deleted from the Project panel: the tab reads the disk again and shows
    /// the file deleted (L160).
    pub(crate) fn recheck(&self, cx: &mut Context<Self>) {
        if let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        {
            document.update(cx, FileDocument::recheck);
        }
    }

    /// The name the tab shows: the file's.
    pub fn title(&self) -> String {
        self.file.path.file_name().map_or_else(
            || self.file.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// The message the tab shows instead of the file: the loading one while it reads.
    pub fn message(&self, cx: &App) -> Option<&str> {
        match &self.content {
            Content::Loading => Some(OPENING_FILE),
            Content::Message(message) => Some(message),
            Content::TooLarge => Some(FILE_TOO_LARGE),
            Content::Text {
                document: Some(document),
                ..
            } => {
                let document = document.read(cx);
                document
                    .problem()
                    .filter(|_| !document.deleted())
                    .map(problem_message)
            }
            Content::Text { document: None, .. } | Content::Image(_) => None,
        }
    }

    /// Whether the tab still reads its file.
    pub const fn is_loading(&self) -> bool {
        matches!(self.content, Content::Loading)
    }

    /// Whether opening the file failed: it is gone, was replaced by a folder, could not be read,
    /// or its checkout is not the thread's.
    pub const fn failed(&self) -> bool {
        self.failed
    }

    /// The text of a text file, once read.
    pub fn text(&self, cx: &App) -> Option<String> {
        match &self.content {
            Content::Text { buffer, .. } => Some(buffer.read(cx).text()),
            _ => None,
        }
    }

    /// The editor of a text file, once read.
    pub const fn editor(&self) -> Option<&Entity<Editor>> {
        match &self.content {
            Content::Text { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub(crate) const fn document(&self) -> Option<&Entity<FileDocument>> {
        match &self.content {
            Content::Text {
                document: Some(document),
                ..
            } => Some(document),
            _ => None,
        }
    }

    /// The name of the file's language, which colors it; none for plain text.
    pub fn language_name(&self, cx: &App) -> Option<String> {
        match &self.content {
            Content::Text { buffer, .. } => buffer
                .read(cx)
                .language()
                .map(|language| language.name().to_string()),
            _ => None,
        }
    }

    /// Whether the file is text the person cannot write: outside what the edit tools write, or
    /// without the permission to.
    pub fn read_only(&self, cx: &App) -> bool {
        match &self.content {
            Content::Text {
                document: Some(document),
                ..
            } => document.read(cx).read_only(),
            _ => false,
        }
    }

    /// Whether the file was deleted on the disk, or replaced by a folder, after it opened: the tab
    /// shows its last contents (L160).
    pub fn deleted(&self, cx: &App) -> bool {
        match &self.content {
            Content::Text {
                document: Some(document),
                ..
            } => document.read(cx).deleted(),
            _ => false,
        }
    }

    /// Whether an edit was refused since the file was deleted.
    pub fn edit_refused(&self, cx: &App) -> bool {
        match &self.content {
            Content::Text {
                document: Some(document),
                ..
            } => document.read(cx).refused(),
            _ => false,
        }
    }

    /// Hides the error of a refused edit, as "Dismiss Error".
    pub fn dismiss_refusal(&self, cx: &mut App) {
        if let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        {
            document.update(cx, FileDocument::dismiss_refusal);
        }
    }

    /// Whether the last reload kept the disk's lines where the person had changed them, with the
    /// notice that offers "Restore my edit".
    pub fn overlapped(&self, cx: &App) -> bool {
        match &self.content {
            Content::Text {
                document: Some(document),
                ..
            } => document.read(cx).overlapped(),
            _ => false,
        }
    }

    /// Hides the notice of the overlap, keeping the disk's lines.
    pub fn dismiss_overlap(&self, cx: &mut App) {
        if let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        {
            document.update(cx, FileDocument::dismiss_overlap);
        }
    }

    /// Whether the tab shows an image.
    pub const fn is_image(&self) -> bool {
        matches!(self.content, Content::Image(_))
    }

    /// The row of the caret, counted from zero.
    pub fn caret_row(&self, cx: &App) -> Option<u32> {
        let editor = self.editor()?.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let offset = editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot);
        Some(snapshot.offset_to_point(offset).row)
    }

    /// The display options of the tab.
    pub const fn options(&self) -> DisplayOptions {
        self.options
    }

    /// Whether the file is Markdown, which has a preview.
    pub const fn is_markdown(&self) -> bool {
        matches!(&self.content, Content::Text { markdown: true, .. })
    }

    /// Whether the Markdown file shows rendered.
    pub const fn shows_preview(&self) -> bool {
        self.preview && self.is_markdown()
    }

    /// The image viewer's zoom, relative to the fit.
    pub const fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The matches of the search, as offsets of the text, and the selected one.
    pub fn search_matches(&self) -> Option<(&[Range<usize>], Option<usize>)> {
        self.search
            .as_ref()
            .map(|search| (search.matches.as_slice(), search.active))
    }

    /// The symbols of the file, as the outline picker lists them.
    pub fn outline_items(&self, cx: &App) -> Vec<OutlineItem<language::Anchor>> {
        let Content::Text { buffer, .. } = &self.content else {
            return Vec::new();
        };
        outline_items(buffer.read(cx), cx)
    }

    /// The symbol at the caret, innermost, for the breadcrumb.
    pub fn breadcrumb(&self, cx: &App) -> Option<OutlineItem<language::Anchor>> {
        let Content::Text { buffer, editor, .. } = &self.content else {
            return None;
        };
        let editor = editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let offset = editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot);
        buffer
            .read(cx)
            .snapshot()
            .symbols_containing(offset.0, Some(cx.theme().syntax()))
            .pop()
    }

    /// The outline picker, while it is open.
    pub fn outline_picker(&self) -> Option<&Entity<SearchMenu<OutlineDelegate>>> {
        self.outline.as_ref().map(|(menu, _)| menu)
    }

    fn load(&mut self, disk: FileDisk, image_limit: u64, window: &Window, cx: &Context<Self>) {
        let path = self.file.path.clone();
        let svg = cx.svg_renderer();
        let read = cx.background_spawn(async move { read(&disk, image_limit, svg) });
        let registry = crate::languages::registry(cx);
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let language = match read {
                Read::Text(..) => crate::languages::for_path(&registry, &path).await,
                _ => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.show(read, language, registry, window, cx);
            })
            .ok();
        }));
    }

    fn show(
        &mut self,
        read: Read,
        language: Option<Arc<language::Language>>,
        registry: Arc<language::LanguageRegistry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = self.focus.contains_focused(window, cx);
        self.failed = matches!(
            read,
            Read::Failed(_) | Read::Message(FILE_UNAVAILABLE | REPLACED_BY_FOLDER)
        );
        self.content = match read {
            Read::Text(text) => self.text_content(text, language, registry, window, cx),
            Read::Image(path) => Content::Image(path),
            Read::Message(message) => Content::Message(message.into()),
            Read::TooLarge => Content::TooLarge,
            Read::Failed(error) => Content::Message(error.into()),
        };
        if matches!(self.content, Content::Image(_)) {
            cx.on_release_in(window, |tab, window, _| {
                if let Content::Image(image) = &tab.content {
                    window.drop_image(image.clone()).ok();
                }
            })
            .detach();
        }
        if let Some(row) = self.pending_row.take() {
            self.go_to_row(row, window, cx);
        }
        self.reset_comment_blocks(cx);
        self.connect_authorship(cx);
        self.restyle(window, cx);
        self.install_language(window, cx);
        if had_focus {
            window.focus(&self.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn text_content(
        &self,
        initial: DiskText,
        language: Option<Arc<language::Language>>,
        registry: Arc<language::LanguageRegistry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Content {
        let markdown = language
            .as_ref()
            .is_some_and(|language| language.name().as_ref() == "Markdown");
        let document = match &self.disk {
            Some(disk) => FileDocument::open(
                disk.clone(),
                initial,
                |text, cx| {
                    cx.new(|cx| {
                        let mut buffer = Buffer::local(text, cx);
                        buffer.set_language_registry(registry);
                        buffer.set_language(language, cx);
                        buffer
                    })
                },
                cx,
            ),
            None => unreachable!("only a local file is read"),
        };
        let buffer = document.read(cx).buffer().clone();
        let multibuffer = cx.new(|cx| MultiBuffer::singleton(buffer.clone(), cx));
        let options = self.options;
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(EditorMode::full(), multibuffer, None, window, cx);
            // Zed's Vim takes the editor whenever `vim_mode` is on, as the composer (#204).
            editor.set_use_modal_editing(true);
            editor.set_show_git_diff_gutter(false, cx);
            editor.set_show_code_actions(false, cx);
            editor.set_show_runnables(false, cx);
            editor.set_show_breakpoints(false, cx);
            editor.set_show_bookmarks(false, cx);
            apply_options(&mut editor, options, cx);
            editor
        });
        let events = cx.subscribe_in(
            &editor,
            window,
            |this, editor, event: &EditorEvent, window, cx| match event {
                EditorEvent::InputHandled { .. } => {
                    this.refuse_deleted_edit(cx);
                }
                EditorEvent::InputIgnored { .. } => this.vim_input_ignored(editor, window, cx),
                EditorEvent::TransactionBegun { .. } => this.vim_edit_transaction(cx),
                EditorEvent::Blurred => this.clear_vim_edit_operator(),
                EditorEvent::BufferEdited => {
                    this.refresh_search_matches(window, cx);
                    this.refresh_attribution(cx);
                }
                EditorEvent::Edited { .. } | EditorEvent::SelectionsChanged { .. } => {
                    this.clear_vim_message();
                    this.render_markdown(window, cx);
                    cx.notify();
                }
                _ => {}
            },
        );
        let observed = cx.observe(&document, |_, _, cx| cx.notify());
        let vim_edits = Self::capture_vim_edits(&editor, cx);
        Content::Text {
            editor,
            buffer,
            document: Some(document),
            markdown,
            _events: events,
            _document: Some(observed),
            _vim_edits: vim_edits,
        }
    }

    fn refuse_deleted_edit(&self, cx: &mut Context<Self>) -> bool {
        let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        else {
            return false;
        };
        document.update(cx, FileDocument::refuse_edit)
    }

    fn capture_edit<A: gpui::Action>(&mut self, _: &A, _: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_deleted_edit(cx) {
            cx.stop_propagation();
        }
    }

    /// Puts the caret at the start of the row, counted from zero, in the middle of the view: the
    /// last row for one past the end.
    pub fn go_to_row(&mut self, row: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Text { buffer, editor, .. } = &self.content else {
            self.pending_row = Some(row);
            return;
        };
        let offset = {
            let buffer = buffer.read(cx);
            let row = row.min(buffer.max_point().row);
            buffer.point_to_offset(Point::new(row, 0))
        };
        let editor = editor.clone();
        // A link to a row shows the source, where the row is.
        self.set_preview(false, window, cx);
        select(&editor, offset..offset, window, cx);
        cx.notify();
    }

    /// Selects the bytes `range` of the text, as the person does with the mouse.
    pub fn select_text(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Content::Text { editor, .. } = &self.content {
            let editor = editor.clone();
            select(&editor, range, window, cx);
            cx.notify();
        }
    }

    /// ⇥ and ⇧⇥ in a Markdown file: the list items of the selected lines move in or out by two
    /// spaces, as the reference's `shift_list_items`; elsewhere the keys indent as in any file.
    pub fn shift_list_items(&mut self, indent: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shift_list_lines(indent, cx)
            && let Content::Text { editor, .. } = &self.content
        {
            editor.update(cx, |editor, cx| {
                if indent {
                    editor.tab(&editor::actions::Tab, window, cx);
                } else {
                    editor.backtab(&editor::actions::Backtab, window, cx);
                }
            });
        }
    }

    /// ↩ in a Markdown file, as the reference's `insert_newline`: an item of a list or a quote
    /// continues on the new line, with the next number of a numbered list; an empty item loses
    /// its marker, which ends the list. Elsewhere, a plain new line.
    pub fn insert_newline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.continue_list(window, cx)
            && let Content::Text { editor, .. } = &self.content
        {
            editor.update(cx, |editor, cx| {
                editor.newline(&editor::actions::Newline, window, cx);
            });
        }
    }

    fn continue_list(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::markdown::{Continuation, code_block_around, list_continuation};

        let Content::Text {
            editor,
            buffer,
            document: Some(document),
            markdown: true,
            ..
        } = &self.content
        else {
            return false;
        };
        if !document.read(cx).writable() {
            return false;
        }
        let (caret, offset) = {
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let selection = editor.selections.newest_anchor();
            if editor.selections.count() != 1 || selection.start != selection.end {
                return false;
            }
            let offset = selection.head().to_offset(&snapshot);
            (snapshot.offset_to_point(offset), offset.0)
        };
        let line: String = {
            let buffer = buffer.read(cx);
            let end = Point::new(caret.row, buffer.line_len(caret.row));
            buffer
                .text_for_range(Point::new(caret.row, 0)..end)
                .collect()
        };
        let continuation = list_continuation(&line, caret.column as usize);
        if continuation == Continuation::None {
            return false;
        }
        let source = buffer.read(cx).text();
        if code_block_around(&source, std::iter::once(0..source.len()), &(offset..offset)).is_some()
        {
            return false;
        }
        match continuation {
            Continuation::None => false,
            Continuation::Prefix(prefix) => {
                editor.update(cx, |editor, cx| {
                    editor.insert(&format!("\n{prefix}"), window, cx);
                });
                true
            }
            Continuation::End { marker } => {
                let line_start = offset - caret.column as usize;
                let start = MultiBufferOffset(line_start + marker.start);
                let end = MultiBufferOffset(line_start + marker.end);
                editor.update(cx, |editor, cx| {
                    editor.transact(window, cx, |editor, _, cx| {
                        editor.edit([(start..end, "")], cx);
                    });
                });
                true
            }
        }
    }

    /// Moves the list items of the selected lines; false when none is a list item.
    fn shift_list_lines(&self, indent: bool, cx: &mut Context<Self>) -> bool {
        let Content::Text {
            editor,
            buffer,
            document: Some(document),
            markdown: true,
            ..
        } = &self.content
        else {
            return false;
        };
        if !document.read(cx).writable() {
            return false;
        }
        let rows = {
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let selection = editor.selections.newest_anchor();
            let (start, end) = (
                snapshot
                    .offset_to_point(selection.start.to_offset(&snapshot))
                    .row,
                snapshot
                    .offset_to_point(selection.end.to_offset(&snapshot))
                    .row,
            );
            start.min(end)..=start.max(end)
        };
        let edits: Vec<(Range<Point>, &str)> = {
            let buffer = buffer.read(cx);
            rows.filter_map(|row| {
                let start = Point::new(row, 0);
                let line: String = buffer
                    .text_for_range(start..Point::new(row, buffer.line_len(row)))
                    .collect();
                if !crate::markdown::is_list_item(&line) {
                    return None;
                }
                if indent {
                    return Some((start..start, LIST_INDENT));
                }
                let spaces = line.len() - line.trim_start_matches(' ').len();
                let removed = u32::try_from(spaces.min(LIST_INDENT.len())).unwrap_or(0);
                (removed > 0).then(|| (start..Point::new(row, removed), ""))
            })
            .collect()
        };
        let items = !edits.is_empty();
        buffer.update(cx, |buffer, cx| buffer.edit(edits, None, cx));
        items
    }

    /// The "…" menu's line numbers.
    pub fn toggle_line_numbers(&mut self, cx: &mut Context<Self>) {
        self.options.line_numbers = !self.options.line_numbers;
        self.apply_options(cx);
    }

    /// The "…" menu's soft wrap.
    pub fn toggle_soft_wrap(&mut self, cx: &mut Context<Self>) {
        self.options.soft_wrap = !self.options.soft_wrap;
        self.apply_options(cx);
    }

    fn apply_options(&self, cx: &mut Context<Self>) {
        if let Content::Text { editor, .. } = &self.content {
            let (options, preview) = (self.options, self.shows_preview());
            editor.update(cx, |editor, cx| {
                apply_options(editor, options, cx);
                if preview {
                    // Rendered Markdown wraps, as the composer's.
                    editor.set_soft_wrap_mode(SoftWrap::EditorWidth, cx);
                }
            });
        }
        cx.notify();
    }

    /// Shows a Markdown file rendered or as its source.
    fn set_preview(&mut self, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview != preview {
            self.preview = preview;
            self.restyle(window, cx);
        }
    }

    /// The editor's font and wrap, and its rendering, for the preview or the source.
    fn restyle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Text { editor, .. } = &self.content else {
            return;
        };
        let editor = editor.clone();
        let preview = self.shows_preview();
        editor.update(cx, |editor, cx| {
            editor.set_text_style_refinement(if preview {
                crate::thread_view::prose_style()
            } else {
                gpui::TextStyleRefinement::default()
            });
            cx.notify();
        });
        self.apply_options(cx);
        if preview {
            self.live.render(&editor, window, cx);
        } else {
            self.live.clear(&editor, window, cx);
        }
    }

    /// Renders the Markdown again after an edit or a move of the caret.
    fn render_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_preview() {
            return;
        }
        if let Content::Text { editor, .. } = &self.content {
            let editor = editor.clone();
            self.live.render(&editor, window, cx);
        }
    }

    /// The Markdown button: the rendered file or its source.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_markdown() {
            return;
        }
        let focused = self.focus_handle(cx).contains_focused(window, cx);
        self.set_preview(!self.preview, window, cx);
        if self.preview && self.search.is_some() {
            self.dismiss_search(window, cx);
            return;
        }
        if focused {
            window.focus(&self.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// ⌘F: opens the search bar, with the focus in its field; the search works on the source.
    pub fn deploy_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor().is_none() {
            return;
        }
        self.end_vim_search();
        self.set_preview(false, window, cx);
        let field = if let Some(search) = &self.search {
            search.field.clone()
        } else {
            let field = cx.new(|cx| {
                let mut field = Editor::single_line(window, cx);
                field.set_placeholder_text(SEARCH, window, cx);
                field
            });
            let query = cx.subscribe_in(
                &field,
                window,
                |this, _, event: &EditorEvent, window, cx| {
                    if matches!(event, EditorEvent::BufferEdited) {
                        this.update_matches(window, cx);
                    }
                },
            );
            let blur = cx.on_blur(&field.focus_handle(cx), window, |this, _, _| {
                this.end_vim_search();
            });
            self.search = Some(Search {
                field: field.clone(),
                matches: Vec::new(),
                active: None,
                _query: query,
                _blur: blur,
            });
            field
        };
        field.update(cx, |field, cx| {
            field.select_all(&editor::actions::SelectAll, window, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        cx.notify();
    }

    /// The query typed in the search field.
    pub fn query(&self, cx: &App) -> Option<String> {
        self.search
            .as_ref()
            .map(|search| search.field.read(cx).text(cx))
    }

    /// Sets the query, as typing it would.
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            self.deploy_search(window, cx);
        }
        if let Some(search) = &self.search {
            search
                .field
                .update(cx, |field, cx| field.set_text(query, window, cx));
        }
        self.update_matches(window, cx);
    }

    /// ⌘E: the selected text becomes the query.
    pub fn use_selection_for_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor() else { return };
        let selected = {
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let selection = editor.selections.newest_anchor();
            let (start, end) = (
                selection.start.to_offset(&snapshot).0,
                selection.end.to_offset(&snapshot).0,
            );
            snapshot.text()[start.min(end)..start.max(end)].to_owned()
        };
        if selected.is_empty() {
            return;
        }
        self.set_query(&selected, window, cx);
    }

    fn update_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let searching = self.vim_searching();
        let (Some(search), Content::Text { editor, buffer, .. }) =
            (&mut self.search, &self.content)
        else {
            return;
        };
        let query = search.field.read(cx).text(cx);
        search.matches = find(&buffer.read(cx).text(), &query);
        // Vim's `/` and `?` follow the query from where they started, as Vim's incremental search.
        if let Some(searching) = searching {
            let origin = searching
                .origin
                .to_offset(&editor.read(cx).buffer().read(cx).snapshot(cx))
                .0;
            search.active = next_match(&search.matches, origin, searching.backwards);
            if search.active.is_none() {
                select(editor, origin..origin, window, cx);
            }
            self.show_matches(window, cx);
            return;
        }
        let caret = {
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            editor
                .selections
                .newest_anchor()
                .start
                .to_offset(&snapshot)
                .0
        };
        search.active = (!search.matches.is_empty()).then(|| {
            search
                .matches
                .iter()
                .position(|found| found.start >= caret)
                .unwrap_or(0)
        });
        self.show_matches(window, cx);
    }

    fn refresh_search_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim_searching().is_some() {
            self.update_matches(window, cx);
            return;
        }
        let (Some(caret), Some(search), Content::Text { buffer, .. }) =
            (self.caret(cx), &mut self.search, &self.content)
        else {
            return;
        };
        search.matches = find(&buffer.read(cx).text(), &search.field.read(cx).text(cx));
        search.active = search.matches.iter().position(|found| found.start == caret);
        self.paint_search_matches(cx);
        cx.notify();
    }

    /// ⌘G and ↩: the next match, around the end; ⌘⇧G and ⇧↩: the one before.
    pub fn select_match(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let count = search.matches.len();
        if count == 0 {
            return;
        }
        search.active = Some(match (search.active, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, _) => 0,
        });
        self.show_matches(window, cx);
    }

    fn paint_search_matches(&self, cx: &mut Context<Self>) {
        let (Some(search), Content::Text { editor, .. }) = (&self.search, &self.content) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let ranges = search
                .matches
                .iter()
                .map(|found| {
                    snapshot.anchor_before(MultiBufferOffset(found.start))
                        ..snapshot.anchor_after(MultiBufferOffset(found.end))
                })
                .collect::<Vec<_>>();
            editor.highlight_background(
                editor::HighlightKey::BufferSearchHighlights,
                &ranges,
                |_, theme| theme.colors().search_match_background,
                cx,
            );
        });
    }

    fn show_matches(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.paint_search_matches(cx);
        if let (Some((matches, Some(active))), Some(editor)) =
            (self.search_matches(), self.editor())
            && let Some(found) = matches.get(active)
        {
            // A selection would take Vim to visual mode: the caret goes to the match's start.
            let range = if crate::vim_mode::enabled(cx) {
                found.start..found.start
            } else {
                found.clone()
            };
            select(editor, range, window, cx);
        }
        cx.notify();
    }

    /// ↩ in the search field navigates to the next match or confirms the active Vim search.
    fn confirm_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim_searching().is_some() {
            self.confirm_vim_search(window, cx);
        } else {
            self.select_match(true, window, cx);
        }
    }

    /// ⎋ in the search field: closes the bar and gives the focus back to the file.
    pub fn dismiss_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_vim_search(window, cx);
        if self.search.take().is_none() {
            return;
        }
        if let Content::Text { editor, .. } = &self.content {
            editor.update(cx, |editor, cx| {
                editor
                    .clear_background_highlights(editor::HighlightKey::BufferSearchHighlights, cx);
            });
        }
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// ⌘⇧O: the picker of the file's symbols, as the reference's `FileOutlinePicker`.
    pub fn toggle_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline.take().is_some() {
            window.focus(&self.focus_handle(cx), cx);
            cx.notify();
            return;
        }
        let Content::Text { buffer, .. } = &self.content else {
            return;
        };
        let delegate = OutlineDelegate {
            tab: cx.entity().downgrade(),
            buffer: buffer.downgrade(),
            items: Vec::new(),
            rows: Vec::new(),
        };
        let menu = cx.new(|cx| {
            let mut menu = SearchMenu::new(delegate, window, cx);
            menu.keep(cx.subscribe(buffer, |menu, _, event: &BufferEvent, cx| {
                if matches!(event, BufferEvent::Reparsed) {
                    menu.reload(cx);
                }
            }));
            menu
        });
        let dismissed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.outline = None;
            window.focus(&this.focus_handle(cx), cx);
            cx.notify();
        });
        self.outline = Some((menu, dismissed));
        cx.notify();
    }

    /// Goes to the symbol the outline picker chose, in the source.
    fn go_to_symbol(&mut self, at: language::Anchor, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Text { buffer, editor, .. } = &self.content else {
            return;
        };
        let offset = at.to_offset(&buffer.read(cx).snapshot());
        let editor = editor.clone();
        self.set_preview(false, window, cx);
        select(&editor, offset..offset, window, cx);
        cx.notify();
    }

    /// The viewer's "Zoom In" and "Zoom Out".
    pub fn zoom_by(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let factor = if zoom_in { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        cx.notify();
    }

    /// The viewer's "Fit to View".
    pub fn fit_to_view(&mut self, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        cx.notify();
    }
}

fn apply_options(editor: &mut Editor, options: DisplayOptions, cx: &mut Context<Editor>) {
    // The gutter holds only the numbers: without them the text starts at the edge, as image 7.
    editor.set_show_gutter(options.line_numbers, cx);
    editor.set_show_line_numbers(options.line_numbers, cx);
    editor.set_soft_wrap_mode(
        if options.soft_wrap {
            SoftWrap::EditorWidth
        } else {
            SoftWrap::None
        },
        cx,
    );
}

/// Selects the range of the text, in the middle of the view.
fn select(editor: &Entity<Editor>, range: Range<usize>, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        editor.change_selections(
            SelectionEffects::scroll(Autoscroll::center()),
            window,
            cx,
            |selections| {
                selections
                    .select_ranges([MultiBufferOffset(range.start)..MultiBufferOffset(range.end)]);
            },
        );
    });
}

/// The matches of the query in the text, without regard to case, as Zed's buffer search.
pub fn find(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let haystack = text.to_ascii_lowercase();
    let needle = query.to_ascii_lowercase();
    haystack
        .match_indices(&needle)
        .map(|(start, found)| start..start + found.len())
        .collect()
}

/// Whether the file opens in the image viewer, by its extension.
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Reads the file inside the checkout. A path that leaves the checkout counts as unavailable.
fn read(disk: &FileDisk, image_limit: u64, svg: SvgRenderer) -> Read {
    let (file, real) = match open(&disk.root, &disk.path) {
        Ok(file) => file,
        Err(instead) => return instead,
    };
    if is_image(&disk.path) {
        image_file(file, &disk.path, image_limit, svg)
    } else {
        disk.read_text(file, real).map(|read| match read {
            Ok(text) => Read::Text(text),
            Err(FileProblem::TooLarge) => Read::TooLarge,
            Err(problem) => Read::Message(problem_message(problem)),
        })
    }
    .unwrap_or_else(io_error)
}

fn open(root: &Path, path: &Path) -> Result<(File, PathBuf), Read> {
    let inside = !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    if !inside {
        return Err(Read::Message(FILE_UNAVAILABLE));
    }
    let entry =
        trama_tools::path::resolve_path(root, path).map_err(|_| Read::Message(FILE_UNAVAILABLE))?;
    let file = entry.open_file().map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    if metadata.is_dir() {
        return Err(Read::Message(REPLACED_BY_FOLDER));
    }
    if !metadata.is_file() {
        return Err(Read::Message(FILE_UNAVAILABLE));
    }
    Ok((file, entry.real))
}

fn image_file(file: File, path: &Path, limit: u64, svg: SvgRenderer) -> std::io::Result<Read> {
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Ok(Read::TooLarge);
    }
    let image =
        decode_image(&bytes, path, svg).map_or(Read::Message(IMAGE_UNDECODABLE), Read::Image);
    Ok(image)
}

fn decode_image(bytes: &[u8], path: &Path, svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    if let Ok(format) = ImageFormat::from_path(path) {
        reader.set_format(format);
    }
    let mut reader = reader.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some((MAX_IMAGE_PIXELS * 4) as u64);
    let frames = match reader.format() {
        Some(ImageFormat::Gif) => {
            let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits).ok()?;
            collect_frames(decoder.into_frames())?
        }
        Some(ImageFormat::WebP) => {
            let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits).ok()?;
            if decoder.has_animation() {
                collect_frames(decoder.into_frames())?
            } else {
                vec![decode_still(decoder)?]
            }
        }
        Some(_) => {
            reader.limits(limits);
            vec![decode_still(reader.into_decoder().ok()?)?]
        }
        None => return svg.render_single_frame(bytes, 1.).ok(),
    };
    Some(Arc::new(RenderImage::new(frames)))
}

fn decode_still(mut decoder: impl image::ImageDecoder) -> Option<image::Frame> {
    let orientation = decoder.orientation().ok()?;
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let mut frame = image::Frame::new(image.into_rgba8());
    swap_red_and_blue(&mut frame);
    Some(frame)
}

fn collect_frames(frames: image::Frames<'_>) -> Option<Vec<image::Frame>> {
    let mut remaining = MAX_IMAGE_PIXELS;
    let mut decoded = Vec::new();
    for (index, frame) in frames.enumerate() {
        if index == MAX_IMAGE_FRAMES {
            return None;
        }
        let mut frame = frame.ok()?;
        remaining = remaining.checked_sub(frame.buffer().as_raw().len() / 4)?;
        swap_red_and_blue(&mut frame);
        decoded.push(frame);
    }
    (!decoded.is_empty()).then_some(decoded)
}

fn swap_red_and_blue(frame: &mut image::Frame) {
    for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

const fn problem_message(problem: FileProblem) -> &'static str {
    match problem {
        FileProblem::Deleted => FILE_UNAVAILABLE,
        FileProblem::Unavailable => FILE_READ_FAILED,
        FileProblem::Folder => REPLACED_BY_FOLDER,
        FileProblem::Binary => FILE_IS_BINARY,
        FileProblem::TooLarge => FILE_TOO_LARGE,
    }
}

/// A file that is gone is unavailable, as the reference says; another error shows as it is.
fn io_error(error: std::io::Error) -> Read {
    if error.kind() == std::io::ErrorKind::NotFound {
        Read::Message(FILE_UNAVAILABLE)
    } else {
        Read::Failed(error.to_string())
    }
}

/// The outline picker's rows: the symbols that match the query, indented by depth.
pub struct OutlineDelegate {
    tab: WeakEntity<FileTab>,
    buffer: WeakEntity<Buffer>,
    items: Vec<OutlineItem<language::Anchor>>,
    rows: Vec<usize>,
}

fn outline_items(buffer: &Buffer, cx: &App) -> Vec<OutlineItem<language::Anchor>> {
    buffer.snapshot().outline(Some(cx.theme().syntax())).items
}

impl std::fmt::Debug for OutlineDelegate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutlineDelegate")
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl OutlineDelegate {
    /// The text of each row the picker shows.
    pub fn labels(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|&item| self.items[item].text.to_string())
            .collect()
    }
}

impl SearchMenuDelegate for OutlineDelegate {
    fn placeholder(&self) -> &'static str {
        "Search symbols…"
    }

    fn update(&mut self, query: &str, cx: &App) {
        self.items = self
            .buffer
            .upgrade()
            .map_or_else(Vec::new, |buffer| outline_items(buffer.read(cx), cx));
        let mut ranked = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| search_rank(query, &item.text).map(|rank| (rank, index)))
            .collect::<Vec<_>>();
        if !query.is_empty() {
            ranked.sort();
        }
        self.rows = ranked.into_iter().map(|(_, index)| index).collect();
    }

    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn selectable(&self, _: usize) -> bool {
        true
    }

    fn render_row(&self, row: usize, _: bool) -> AnyElement {
        let item = &self.items[self.rows[row]];
        let depth = f32::from(u16::try_from(item.depth).unwrap_or(u16::MAX));
        div()
            .debug_selector(move || format!("file-outline-row-{row}"))
            .pl(px(12.0f32.mul_add(depth, 8.)))
            .pr_2()
            .py_0p5()
            .font_family(".ZedMono")
            .text_sm()
            .child(
                StyledText::new(item.text.clone()).with_highlights(item.highlight_ranges.clone()),
            )
            .into_any_element()
    }

    fn confirm(&mut self, row: usize, window: &mut Window, cx: &mut App) {
        let at = self.items[self.rows[row]].range.start;
        self.tab
            .update(cx, |tab, cx| tab.go_to_symbol(at, window, cx))
            .ok();
    }
}

impl FileTab {
    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let path = self.file.path.display().to_string();
        let breadcrumb = self.breadcrumb(cx);
        let is_text = self.editor().is_some();
        h_flex()
            .debug_selector(|| "file-path-header".to_owned())
            .h(px(30.))
            .flex_none()
            .px_2()
            .gap_1()
            .justify_between()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .gap_1()
                    .font_family(".ZedMono")
                    .text_sm()
                    .child(
                        div()
                            .debug_selector(|| "toggle-file-finder".to_owned())
                            .child(
                                ButtonLike::new("toggle-file-finder")
                                    .child(
                                        Label::new(path)
                                            .size(LabelSize::Small)
                                            .color(Color::Muted)
                                            .truncate(),
                                    )
                                    .tooltip(|_, cx| {
                                        Tooltip::for_action(
                                            GO_TO_FILE,
                                            &crate::ToggleFileFinder,
                                            cx,
                                        )
                                    })
                                    .on_click(|_, window, cx| {
                                        window
                                            .dispatch_action(Box::new(crate::ToggleFileFinder), cx);
                                    }),
                            ),
                    )
                    .when_some(breadcrumb.filter(|_| is_text), |this, item| {
                        this.child(
                            div()
                                .debug_selector(|| "toggle-file-outline".to_owned())
                                .child(
                                    ButtonLike::new("toggle-file-outline")
                                        .child(
                                            h_flex()
                                                .gap_1()
                                                .child(
                                                    Label::new("›")
                                                        .size(LabelSize::Small)
                                                        .color(Color::Muted),
                                                )
                                                .child(
                                                    StyledText::new(item.text)
                                                        .with_highlights(item.highlight_ranges),
                                                ),
                                        )
                                        .tooltip(|_, cx| {
                                            Tooltip::for_action(
                                                SHOW_SYMBOL_OUTLINE,
                                                &crate::ToggleOutline,
                                                cx,
                                            )
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_outline(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(h_flex().flex_none().gap_1().map(|this| {
                if self.is_image() {
                    this.children(self.render_zoom_buttons(cx))
                } else {
                    this.when(self.read_only(cx), |this| {
                        this.child(
                            div().debug_selector(|| "file-read-only".to_owned()).child(
                                Label::new(READ_ONLY)
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                        )
                    })
                    .children(self.render_revision_controls(cx))
                    .when(is_text, |this| this.child(self.render_text_tools(cx)))
                }
            }))
    }

    fn render_text_tools(&self, cx: &Context<Self>) -> impl IntoElement {
        let options = self.options;
        let preview = self.shows_preview();
        let tab = cx.entity().downgrade();
        h_flex()
            .gap_1()
            .child(tool_button(
                "toggle-file-search",
                IconName::MagnifyingGlass,
                Color::Muted,
                SEARCH,
                Some(&Find),
                cx.listener(|this, _, window, cx| this.deploy_search(window, cx)),
            ))
            .when(self.is_markdown(), |this| {
                this.child(tool_button(
                    "toggle-markdown-preview",
                    IconName::Pencil,
                    Color::Custom(color(style::ACTIVE_ICON)),
                    if preview {
                        SHOW_MARKDOWN_SOURCE
                    } else {
                        SHOW_MARKDOWN_PREVIEW
                    },
                    None,
                    cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)),
                ))
            })
            .child(self.render_comment_button(cx))
            .child(
                div()
                    .debug_selector(|| "file-actions-menu".to_owned())
                    .child(
                        PopoverMenu::new("file-actions-menu")
                            .anchor(gpui::Anchor::TopRight)
                            .attach(gpui::Anchor::BottomRight)
                            .menu(move |window, cx| {
                                let tab = tab.clone();
                                Some(display_options_menu(tab, options, window, cx))
                            })
                            .trigger_with_tooltip(
                                IconButton::new("file-actions-menu", IconName::Ellipsis)
                                    .icon_size(IconSize::Small),
                                Tooltip::text(DISPLAY_OPTIONS),
                            ),
                    ),
            )
    }

    fn render_zoom_buttons(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut buttons = Vec::new();
        if (self.zoom - 1.0).abs() > f32::EPSILON {
            buttons.push(
                tool_button(
                    "image-fit",
                    IconName::Crosshair,
                    Color::Muted,
                    FIT_TO_VIEW,
                    None,
                    cx.listener(|this, _, _, cx| this.fit_to_view(cx)),
                )
                .into_any_element(),
            );
        }
        buttons.push(
            tool_button(
                "image-zoom-out",
                IconName::Dash,
                Color::Muted,
                ZOOM_OUT,
                None,
                cx.listener(|this, _, _, cx| this.zoom_by(false, cx)),
            )
            .into_any_element(),
        );
        buttons.push(
            tool_button(
                "image-zoom-in",
                IconName::Plus,
                Color::Muted,
                ZOOM_IN,
                None,
                cx.listener(|this, _, _, cx| this.zoom_by(true, cx)),
            )
            .into_any_element(),
        );
        buttons
    }

    /// The error of an edit refused in a deleted file (L160), with "Dismiss Error".
    fn render_refused(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        else {
            return None;
        };
        if !document.read(cx).refused() {
            return None;
        }
        let dismiss = document.downgrade();
        Some(
            h_flex()
                .debug_selector(|| "file-edit-refused".to_owned())
                .h(px(32.))
                .flex_none()
                .px_2()
                .gap_2()
                .border_b_1()
                .border_color(color(style::BORDER_VARIANT))
                .child(
                    Icon::new(IconName::Warning)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(EDIT_REFUSED)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    ),
                )
                .child(
                    div().debug_selector(|| "dismiss-error".to_owned()).child(
                        IconButton::new("dismiss-error", IconName::Close)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text(DISMISS_ERROR))
                            .on_click(move |_, _, cx| {
                                dismiss.update(cx, FileDocument::dismiss_refusal).ok();
                            }),
                    ),
                ),
        )
    }

    /// The notice of a reload that kept the disk's lines where the person had changed them.
    fn render_overlap(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        else {
            return None;
        };
        let state = document.read(cx);
        if !state.overlapped() || !state.writable() {
            return None;
        }
        let (restore, dismiss) = (document.downgrade(), document.downgrade());
        Some(
            h_flex()
                .debug_selector(|| "file-overlap-notice".to_owned())
                .h(px(32.))
                .flex_none()
                .px_2()
                .gap_2()
                .border_b_1()
                .border_color(color(style::BORDER_VARIANT))
                .child(
                    Icon::new(IconName::Warning)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(OVERLAP_NOTICE)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    ),
                )
                .child(
                    div().debug_selector(|| "restore-my-edit".to_owned()).child(
                        Button::new("restore-my-edit", RESTORE_MY_EDIT)
                            .size(ButtonSize::Compact)
                            .style(ButtonStyle::Outlined)
                            .on_click(move |_, _, cx| {
                                restore.update(cx, FileDocument::restore).ok();
                            }),
                    ),
                )
                .child(
                    div().debug_selector(|| "dismiss-overlap".to_owned()).child(
                        IconButton::new("dismiss-overlap", IconName::Close)
                            .icon_size(IconSize::Small)
                            .on_click(move |_, _, cx| {
                                dismiss.update(cx, FileDocument::dismiss_overlap).ok();
                            }),
                    ),
                ),
        )
    }

    fn render_search(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let search = self.search.as_ref()?;
        Some(
            h_flex()
                .debug_selector(|| "file-search-bar".to_owned())
                .key_context(SEARCH_BAR_CONTEXT)
                .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                    this.confirm_search(window, cx);
                }))
                .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                    this.dismiss_search(window, cx);
                }))
                .h(px(32.))
                .flex_none()
                .px_2()
                .gap_2()
                .border_b_1()
                .border_color(color(style::BORDER_VARIANT))
                .child(
                    Icon::new(IconName::MagnifyingGlass)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .child(div().flex_1().child(search.field.clone())),
        )
    }

    fn render_content(&self, cx: &Context<Self>) -> AnyElement {
        if let Content::Text {
            document: Some(document),
            ..
        } = &self.content
            && let Some(problem) = document.read(cx).problem()
            && !document.read(cx).deleted()
        {
            return if problem == FileProblem::TooLarge {
                Self::render_too_large(cx)
            } else {
                state(problem_message(problem).into())
            };
        }
        match &self.content {
            Content::Loading => state(OPENING_FILE.into()),
            Content::Message(message) => state(message.clone()),
            Content::TooLarge => Self::render_too_large(cx),
            Content::Image(file) => {
                let zoom = self.zoom;
                div()
                    .id("image-viewer")
                    .debug_selector(|| "image-viewer".to_owned())
                    .size_full()
                    .overflow_scroll()
                    .child(
                        div().w(relative(zoom)).h(relative(zoom)).child(
                            img(Arc::clone(file))
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .with_fallback(|| state(IMAGE_UNDECODABLE.into())),
                        ),
                    )
                    .into_any_element()
            }
            Content::Text {
                editor, markdown, ..
            } => self.render_editor(editor, *markdown, cx).into_any_element(),
        }
    }

    fn render_editor(
        &self,
        editor: &Entity<Editor>,
        markdown: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        use editor::actions::{Backspace, Backtab, Cut, Delete, Newline, Paste, Redo, Tab, Undo};

        let selector = if markdown && self.preview {
            "markdown-preview"
        } else {
            "file-editor"
        };
        div()
            .debug_selector(move || selector.to_owned())
            .key_context(FILE_EDITOR_CONTEXT)
            .size_full()
            .capture_action(cx.listener(Self::capture_edit::<Backspace>))
            .capture_action(cx.listener(Self::capture_edit::<Backtab>))
            .capture_action(cx.listener(Self::capture_edit::<Cut>))
            .capture_action(cx.listener(Self::capture_edit::<Delete>))
            .capture_action(cx.listener(Self::capture_edit::<Newline>))
            .capture_action(cx.listener(Self::capture_edit::<Paste>))
            .capture_action(cx.listener(Self::capture_edit::<Redo>))
            .capture_action(cx.listener(Self::capture_edit::<Tab>))
            .capture_action(cx.listener(Self::capture_edit::<Undo>))
            .capture_action(cx.listener(Self::capture_edit::<IndentListItem>))
            .capture_action(cx.listener(Self::capture_edit::<OutdentListItem>))
            .capture_action(cx.listener(Self::capture_edit::<InsertNewline>))
            .child(editor.clone())
    }
}

impl FileTab {
    /// "File too large", with "Open in Default App" (L156).
    fn render_too_large(cx: &Context<Self>) -> AnyElement {
        v_flex()
            .debug_selector(|| format!("file-tab-state-{FILE_TOO_LARGE}"))
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(Label::new(FILE_TOO_LARGE).color(Color::Muted))
            .child(
                div()
                    .debug_selector(|| "open-in-default-app".to_owned())
                    .child(
                        Button::new("open-in-default-app", OPEN_IN_DEFAULT_APP)
                            .style(ButtonStyle::Outlined)
                            .on_click(cx.listener(|this, _, _, cx| this.open_in_default_app(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Opens the tab's file in the system's app for it, as the file links did before #200.
    pub fn open_in_default_app(&self, cx: &App) {
        let Some(root) = self.file.root() else {
            return;
        };
        if let Ok(url) = url::Url::from_file_path(root.join(&self.file.path)) {
            cx.open_url(url.as_str());
        } else {
            tracing::warn!(path = %self.file.path.display(), "the file has no URL");
        }
    }
}

/// The message of §6.7 in the middle of the tab.
fn state(message: SharedString) -> AnyElement {
    let selector = format!("file-tab-state-{message}");
    div()
        .debug_selector(move || selector)
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .child(Label::new(message).color(Color::Muted))
        .into_any_element()
}

fn tool_button(
    id: &'static str,
    icon: IconName,
    icon_color: Color,
    tooltip: &'static str,
    action: Option<&'static dyn gpui::Action>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div().debug_selector(move || id.to_owned()).child(
        IconButton::new(id, icon)
            .icon_size(IconSize::Small)
            .icon_color(icon_color)
            .tooltip(move |_, cx| match action {
                Some(action) => Tooltip::for_action(tooltip, action, cx),
                None => Tooltip::simple(tooltip, cx),
            })
            .on_click(on_click),
    )
}

/// The labels of "…" (Display Options), as the reference's `build_file_actions_menu`.
///
/// Each label says what the entry will do. The attribution highlights come only when someone in
/// the Trama wrote a line of the file: `attribution` says then whether they show.
pub fn display_option_labels(
    options: DisplayOptions,
    attribution: Option<bool>,
) -> Vec<&'static str> {
    let mut labels = vec![
        if options.line_numbers {
            HIDE_LINE_NUMBERS
        } else {
            SHOW_LINE_NUMBERS
        },
        if options.soft_wrap {
            DISABLE_SOFT_WRAP
        } else {
            ENABLE_SOFT_WRAP
        },
    ];
    labels.extend(attribution.map(|shown| {
        if shown {
            HIDE_ATTRIBUTION_HIGHLIGHTS
        } else {
            SHOW_ATTRIBUTION_HIGHLIGHTS
        }
    }));
    labels
}

/// "…" (Display Options), with the entries of [`display_option_labels`].
pub fn display_options_menu(
    tab: WeakEntity<FileTab>,
    options: DisplayOptions,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    ContextMenu::build(window, cx, move |menu, _, cx| {
        let attribution = tab
            .upgrade()
            .and_then(|tab| tab.read(cx).attribution_option());
        let labels = display_option_labels(options, attribution);
        let (numbers, wrap, highlights) = (tab.clone(), tab.clone(), tab);
        let menu = menu
            .entry(
                labels[0],
                Some(Box::new(crate::ToggleLineNumbers)),
                move |_, cx| {
                    numbers.update(cx, FileTab::toggle_line_numbers).ok();
                },
            )
            .entry(
                labels[1],
                Some(Box::new(crate::ToggleSoftWrap)),
                move |_, cx| {
                    wrap.update(cx, FileTab::toggle_soft_wrap).ok();
                },
            );
        match labels.get(2) {
            Some(label) => menu.entry(
                *label,
                Some(Box::new(crate::ToggleAttributionHighlights)),
                move |_, cx| {
                    highlights
                        .update(cx, FileTab::toggle_attribution_highlights)
                        .ok();
                },
            ),
            None => menu,
        }
    })
}

impl Render for FileTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outline = self.outline.as_ref().map(|(menu, _)| {
            gpui::deferred(
                div()
                    .absolute()
                    .top(px(34.))
                    .left(px(8.))
                    .debug_selector(|| "file-outline-picker".to_owned())
                    .child(menu.clone()),
            )
            .with_priority(1)
        });
        let element = v_flex()
            .debug_selector(|| "file-tab".to_owned())
            .relative()
            .size_full();
        Self::with_vim_actions(element, cx)
            .on_action(cx.listener(|this, _: &Find, window, cx| this.deploy_search(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                this.select_match(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, window, cx| {
                this.select_match(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &UseSelectionForFind, window, cx| {
                this.use_selection_for_find(window, cx);
            }))
            .on_action(cx.listener(|this, _: &IndentListItem, window, cx| {
                this.shift_list_items(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OutdentListItem, window, cx| {
                this.shift_list_items(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &InsertNewline, window, cx| {
                this.insert_newline(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleOutline, window, cx| {
                this.toggle_outline(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleLineNumbers, _, cx| {
                this.toggle_line_numbers(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleSoftWrap, _, cx| {
                this.toggle_soft_wrap(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleAttributionHighlights, _, cx| {
                this.toggle_attribution_highlights(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleCommentMode, _, cx| {
                this.toggle_comment_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleCommentVisibility, window, cx| {
                this.toggle_comment_visibility(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::AddComment, window, cx| {
                this.add_comment("", window, cx);
            }))
            .child(self.render_bar(cx))
            .children(self.render_overlap(cx))
            .when(matches!(&self.content, Content::Text { document: Some(document), .. } if document.read(cx).save_failed()), |this| {
                this.child(div().px_2().py_1().debug_selector(|| "file-save-failed".to_owned())
                    .child(Label::new(SAVE_FAILED).size(LabelSize::Small).color(Color::Warning)))
            })
            .children(self.render_refused(cx))
            .children(self.render_attribution_error())
            .children(self.render_language_error())
            .children(self.render_search(cx))
            .child(
                div()
                    .id("file-tab-content")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .track_focus(&self.focus)
                    .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                        this.hover_attribution(event.position, window, cx);
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.leave_attribution(cx);
                        }
                    }))
                    .child(self.render_content(cx))
                    .child(self.measure_comments(cx)),
            )
            .children(self.render_attribution_popover())
            .children(self.render_vim_command(cx))
            .children(outline)
            .children(self.render_comment_options())
    }
}
