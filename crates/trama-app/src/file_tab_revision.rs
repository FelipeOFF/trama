//! The revision of a file tab (#205, L147, L172), as the reference's `render_revision_controls`.
//!
//! The start of each turn records the state of the thread's tree, before the turn's tools. A tab
//! of the latest file offers, beside "Latest", "Before Last Turn": the file as it was before the
//! thread's last turn, as the reference's base of the last turn, which opens in a tab of its own,
//! read only, with how old it is and "View Latest". A tab of a recorded version that is no longer
//! the one before the last turn marks "Historical revision", which only says what the tab shows.
//! Without a version of the file from before the last turn, as for a file the turn created, a tab
//! of the latest file shows no control.

use std::rc::Rc;
use std::sync::Arc;

use editor::{Editor, EditorEvent, EditorMode, MultiBuffer};
use gpui::{AnyElement, App, Context, Entity, Task, WeakEntity, Window};
use language::Buffer;
use trama_core::{Timestamp, TurnId};
use trama_runtime::{FileContent, TurnFile};
use ui::{ContextMenu, PopoverMenu, PopoverMenuHandle, SplitButton, Tooltip, prelude::*};

use super::{Content, DisplayOptions, FILE_IS_BINARY, FileRef, FileTab, LATEST};
use super::{SELECT_FILE_REVISION, apply_options};
use crate::file_pane::FilePane;
use crate::turn_files::TurnFiles;

/// The menu's entries and the button of a recorded version, as the reference's.
pub const RECORDED_VERSION: &str = "Before Last Turn";
pub const HISTORICAL_REVISION: &str = "Historical revision";
pub const VIEW_LATEST: &str = "View Latest";

/// The reference's message for a file without a version from before the last turn, as the turn
/// created it.
pub fn no_version_before_last_turn(path: &std::path::Path) -> String {
    format!(
        "No version of {} is available from before the last turn.",
        path.display()
    )
}
/// What comes before the age of a recorded version.
const CREATED: &str = "Created";

/// What a tab knows of the file's recorded versions.
#[derive(Default)]
pub(super) struct Revision {
    files: Option<TurnFiles>,
    pane: Option<WeakEntity<FilePane>>,
    /// The file as it was before the thread's last turn, once read; none while unknown, or when
    /// the last turn did not record its checkout at its start.
    recorded: Option<Arc<TurnFile>>,
    /// The recorded version the tab shows; none in a tab of the latest file.
    shown: Option<Arc<TurnFile>>,
    menu: PopoverMenuHandle<ContextMenu>,
    task: Option<Task<()>>,
}

/// The recorded version a tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// The recorded state of the tree, as [`TurnFile::state`].
    pub state: i64,
    pub turn: TurnId,
    pub recorded_at: Timestamp,
}

/// An entry of the revision menu: its label, whether it is checked and whether it can be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevisionEntry {
    pub label: &'static str,
    pub checked: bool,
    pub enabled: bool,
}

/// What an entry of the menu opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Latest,
    Recorded,
    Nothing,
}

impl FileTab {
    /// Ties the tab to its pane, which opens the other revisions of the file, and to where it
    /// reads the recorded version; the tab reads it now.
    pub(crate) fn connect(
        &mut self,
        pane: WeakEntity<FilePane>,
        files: Option<TurnFiles>,
        cx: &mut Context<Self>,
    ) {
        self.revision.pane = Some(pane);
        self.revision.files = files;
        self.refresh_recorded(cx);
        self.connect_authorship(cx);
        self.watch_attribution(cx);
    }

    /// Where the tab reads its recorded versions and its line authors.
    pub(super) fn revision_files(&self) -> Option<TurnFiles> {
        self.revision.files.clone()
    }

    /// The document records the person's saves as hers, and the tab reads who wrote its lines,
    /// once the text is read and the tab knows its thread (#209).
    pub(super) fn connect_authorship(&mut self, cx: &mut Context<Self>) {
        let Some(files) = self.revision.files.clone() else {
            return;
        };
        if let Content::Text {
            document: Some(document),
            ..
        } = &self.content
        {
            document.update(cx, |document, _| document.set_authorship(files));
            self.refresh_attribution(cx);
        }
    }

    /// Reads again the file as it was before the thread's last turn, as after a turn ended.
    pub fn refresh_recorded(&mut self, cx: &mut Context<Self>) {
        self.read_recorded(None, cx);
    }

    /// Reads again the recorded version while the menu opens; the open menu follows it.
    fn refresh_menu(&mut self, window: &Window, cx: &Context<Self>) {
        self.read_recorded(Some(window), cx);
    }

    fn read_recorded(&mut self, window: Option<&Window>, cx: &Context<Self>) {
        let (Some(files), Some(root)) = (&self.revision.files, self.file.root()) else {
            return;
        };
        let read = files.read(root.join(&self.file.path));
        let path = self.file.path.clone();
        let read = async move {
            match read.await {
                Ok(recorded) => recorded,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "the recorded version could not be read");
                    None
                }
            }
        };
        self.revision.task = Some(match window {
            None => cx.spawn(async move |this, cx| {
                let recorded = read.await;
                this.update(cx, |this, cx| {
                    this.take_recorded(recorded, cx);
                })
                .ok();
            }),
            Some(window) => cx.spawn_in(window, async move |this, cx| {
                let recorded = read.await;
                this.update_in(cx, |this, window, cx| {
                    if this.take_recorded(recorded, cx) && this.revision.menu.is_deployed() {
                        this.revision.menu.show(window, cx);
                    }
                })
                .ok();
            }),
        });
    }

    /// Keeps the recorded version read; whether it changed.
    fn take_recorded(&mut self, recorded: Option<TurnFile>, cx: &mut Context<Self>) -> bool {
        if self.revision.recorded.as_deref() == recorded.as_ref() {
            return false;
        }
        self.revision.recorded = recorded.map(Arc::new);
        cx.notify();
        true
    }

    /// The file as it was before the thread's last turn, once read.
    pub fn recorded(&self) -> Option<&TurnFile> {
        self.revision.recorded.as_deref()
    }

    /// The recorded version the tab shows; none in a tab of the latest file.
    pub fn shown_revision(&self) -> Option<Shown> {
        let shown = self.revision.shown.as_ref()?;
        Some(Shown {
            state: shown.state,
            turn: shown.turn,
            recorded_at: shown.recorded_at,
        })
    }

    pub(crate) fn shown_file(&self) -> Option<Arc<TurnFile>> {
        self.revision.shown.clone()
    }

    /// Whether the tab shows a recorded version of the file, read only.
    pub const fn is_recorded(&self) -> bool {
        self.revision.shown.is_some()
    }

    /// A tab of the file as a turn recorded it, read only.
    pub(crate) fn recorded_tab(
        file: FileRef,
        recorded: Arc<TurnFile>,
        options: DisplayOptions,
        window: &Window,
        cx: &Context<Self>,
    ) -> Self {
        let mut tab = Self::empty(file, options, cx);
        tab.revision.shown = Some(Arc::clone(&recorded));
        tab.revision.recorded = Some(Arc::clone(&recorded));
        match &recorded.content {
            Some(FileContent::Text(text)) => tab.show_recorded(text.clone(), window, cx),
            Some(_) => tab.content = Content::Message(FILE_IS_BINARY.into()),
            None => {
                let message = no_version_before_last_turn(&tab.file.path);
                tab.content = Content::Message(message.into());
            }
        }
        tab
    }

    fn show_recorded(&mut self, text: String, window: &Window, cx: &Context<Self>) {
        let registry = crate::languages::registry(cx);
        let path = self.file.path.clone();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let language = crate::languages::for_path(&registry, &path).await;
            this.update_in(cx, |this, window, cx| {
                this.content = this.recorded_content(text, language, registry, window, cx);
                this.restyle(window, cx);
                this.install_language(window, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn recorded_content(
        &self,
        text: String,
        language: Option<Arc<language::Language>>,
        registry: Arc<language::LanguageRegistry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Content {
        let markdown = language
            .as_ref()
            .is_some_and(|language| language.name().as_ref() == "Markdown");
        let buffer = cx.new(|cx| {
            let mut buffer = Buffer::local(text, cx);
            buffer.set_language_registry(registry);
            buffer.set_language(language, cx);
            buffer.set_capability(language::Capability::ReadOnly, cx);
            buffer
        });
        let multibuffer = cx.new(|cx| MultiBuffer::singleton(buffer.clone(), cx));
        let options = self.options;
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(EditorMode::full(), multibuffer, None, window, cx);
            editor.set_read_only(true);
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
            |this, _, event: &EditorEvent, window, cx| {
                if matches!(event, EditorEvent::SelectionsChanged { .. }) {
                    this.render_markdown(window, cx);
                    cx.notify();
                }
            },
        );
        let vim_edits = Self::capture_vim_edits(&editor, cx);
        Content::Text {
            editor,
            buffer,
            document: None,
            markdown,
            _events: events,
            _document: None,
            _vim_edits: vim_edits,
        }
    }

    /// The entries of the revision menu, as the reference's: "Latest", checked in a tab of the
    /// latest file; "Before Last Turn", when the file was there before the last turn, checked in
    /// the tab that shows it; and "Historical revision", checked and never enabled, in a tab of a
    /// recorded version that is no longer the one before the last turn. A checked entry cannot be
    /// chosen.
    pub fn revision_entries(&self) -> Vec<RevisionEntry> {
        self.choices().into_iter().map(|(entry, _)| entry).collect()
    }

    fn choices(&self) -> Vec<(RevisionEntry, Choice)> {
        let latest = self.revision.shown.is_none();
        let recorded = self.recorded_version();
        let shows_recorded = recorded.is_some_and(|recorded| {
            self.revision
                .shown
                .as_ref()
                .is_some_and(|shown| shown.state == recorded.state)
        });
        let mut entries = vec![(
            RevisionEntry {
                label: LATEST,
                checked: latest,
                enabled: !latest,
            },
            Choice::Latest,
        )];
        if recorded.is_some() {
            entries.push((
                RevisionEntry {
                    label: RECORDED_VERSION,
                    checked: shows_recorded,
                    enabled: !shows_recorded,
                },
                Choice::Recorded,
            ));
        }
        if !latest && !shows_recorded {
            entries.push((
                RevisionEntry {
                    label: HISTORICAL_REVISION,
                    checked: true,
                    enabled: false,
                },
                Choice::Nothing,
            ));
        }
        entries
    }

    /// The version of the file from before the last turn, when the file was there.
    fn recorded_version(&self) -> Option<&TurnFile> {
        self.revision
            .recorded
            .as_deref()
            .filter(|recorded| recorded.content.is_some())
    }

    /// Opens or closes the revision menu, as a click on its chevron.
    pub fn toggle_revision_menu(&self, window: &mut Window, cx: &mut App) {
        // The menu reads the tab, which may be updating now.
        let menu = self.revision.menu.clone();
        window.defer(cx, move |window, cx| menu.toggle(window, cx));
    }

    /// Opens the latest file, in a tab of its own, from a tab of a recorded version.
    pub fn view_latest(&self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = cx.entity();
        window.defer(cx, move |window, cx| {
            choose(&tab, Choice::Latest, window, cx);
        });
    }

    /// Opens the version of the file from before the last turn in a tab of its own, or the tab
    /// that has it.
    pub fn view_recorded(&self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = cx.entity();
        window.defer(cx, move |window, cx| {
            choose(&tab, Choice::Recorded, window, cx);
        });
    }

    /// The age and the revision button, or nothing in a tab of the latest file without a version
    /// from before the last turn.
    pub(super) fn render_revision_controls(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let shown = self.shown_revision();
        if shown.is_none() && self.recorded_version().is_none() {
            return None;
        }
        let tab = cx.entity().downgrade();
        let left = match shown {
            None => Button::new("view-latest-file", LATEST)
                .size(ButtonSize::Compact)
                .color(Color::Muted),
            Some(_) => Button::new("view-latest-file", VIEW_LATEST)
                .size(ButtonSize::Compact)
                .start_icon(Icon::new(IconName::ArrowUpRight).size(IconSize::XSmall))
                .on_click(cx.listener(|this, _, window, cx| this.view_latest(window, cx))),
        };
        let menu = PopoverMenu::new("file-revision-selector")
            .with_handle(self.revision.menu.clone())
            .anchor(gpui::Anchor::TopRight)
            .attach(gpui::Anchor::BottomRight)
            .on_open(Rc::new({
                let tab = tab.clone();
                move |window, cx| {
                    tab.update(cx, |tab, cx| tab.refresh_menu(window, cx)).ok();
                }
            }))
            .menu(move |window, cx| {
                let tab = tab.upgrade()?;
                Some(revision_menu(&tab, window, cx))
            })
            .trigger_with_tooltip(
                IconButton::new("file-revision-selector-trigger", IconName::ChevronDown)
                    .icon_size(IconSize::XSmall)
                    .size(ButtonSize::Compact),
                Tooltip::text(SELECT_FILE_REVISION),
            );
        let right = div()
            .debug_selector(|| "file-revision-selector-trigger".to_owned())
            .child(menu)
            .into_any_element();
        Some(
            h_flex()
                .debug_selector(|| "file-revision-controls".to_owned())
                .gap_1()
                .children(shown.map(render_age))
                .child(
                    div()
                        .debug_selector(|| "view-latest-file".to_owned())
                        .child(SplitButton::new(left, right)),
                )
                .into_any_element(),
        )
    }
}

/// How old the recorded version is, with the time it was made in the tooltip.
fn render_age(shown: Shown) -> AnyElement {
    let now = trama_core::Clock::now(&trama_core::SystemClock);
    let age = format!(
        "{CREATED} {}",
        crate::time_label::revision_age(shown.recorded_at, now)
    );
    let time = crate::time_label::revision_time(shown.recorded_at, &jiff::Zoned::now());
    div()
        .id("file-revision-age")
        .debug_selector(|| "file-revision-age".to_owned())
        .child(
            h_flex()
                .gap_1()
                .child(
                    Icon::new(IconName::HistoryRerun)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(Label::new(age).size(LabelSize::Small).color(Color::Muted)),
        )
        .tooltip(Tooltip::text(time))
        .into_any_element()
}

/// The revision menu of the tab, as the person opens it from the chevron.
pub fn revision_menu(
    tab: &Entity<FileTab>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let choices = tab.read(cx).choices();
    let tab = tab.downgrade();
    ContextMenu::build(window, cx, move |menu, _, _| {
        choices.iter().fold(menu, |menu, (entry, choice)| {
            let (tab, choice) = (tab.clone(), *choice);
            menu.toggleable_entry_disabled_when(
                entry.label,
                entry.checked,
                !entry.enabled,
                IconPosition::Start,
                None,
                move |window, cx| {
                    if let Some(tab) = tab.upgrade() {
                        choose(&tab, choice, window, cx);
                    }
                },
            )
        })
    })
}

/// Opens what the entry of the menu names, in the tab's pane.
fn choose(tab: &Entity<FileTab>, choice: Choice, window: &mut Window, cx: &mut App) {
    let (pane, file, recorded) = {
        let tab = tab.read(cx);
        (
            tab.revision.pane.as_ref().and_then(WeakEntity::upgrade),
            tab.file.clone(),
            tab.recorded_version().cloned(),
        )
    };
    let Some(pane) = pane else {
        return;
    };
    match (choice, recorded) {
        (Choice::Latest, _) => pane.update(cx, |pane, cx| pane.open(file, None, window, cx)),
        (Choice::Recorded, Some(recorded)) => {
            pane.update(cx, |pane, cx| {
                pane.open_recorded(file, &recorded, window, cx);
            });
        }
        _ => {}
    }
}
