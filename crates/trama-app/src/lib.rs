//! The Trama desktop app, on GPUI and the Zed UI crates (L01). It runs the instance's runtime in
//! the same process (L02) and shows the main window of images 2, 3 and 8: the sidebar, live, and
//! the open thread, with its transcript and the composer at its end, or the τ.

pub mod account;
pub mod assets;
pub mod attention;
pub mod changes_panel;
pub mod changes_tree;
pub mod command_palette;
pub mod composer;
pub mod composer_settings;
pub mod diff_rows;
pub mod diff_tab;
pub mod drawing;
mod file_disk;
pub mod file_document;
pub mod file_pane;
pub mod file_pane_state;
pub mod file_tab;
pub mod highlight;
pub mod highlights_panel;
pub mod host;
pub mod inbox;
pub mod keymap;
pub mod languages;
pub mod line_merge;
pub mod llm_onboarding;
pub mod llm_providers;
#[cfg(unix)]
pub mod login_environment;
pub mod markdown;
pub mod mention_picker;
pub mod model_picker_settings;
pub mod pane_layout;
pub mod project_entry;
pub mod project_panel;
pub mod project_tree;
mod request_form;
pub mod right_drawer;
pub mod right_side_layout;
pub mod search_menu;
pub mod settings_window;
pub mod sidebar;
pub mod sidebar_data;
pub mod sidebar_settings;
pub mod style;
pub mod subthread_tab;
pub mod terminal;
pub mod thread_changes;
pub mod thread_details;
pub mod thread_export;
pub mod thread_list;
pub mod thread_store;
pub mod thread_view;
pub mod time_label;
pub mod transcript;
pub mod turn_files;
pub mod user_menu;
pub mod vim_mode;
pub mod window;

use std::sync::Arc;

use gpui::{
    App, AppContext as _, AssetSource as _, BorrowAppContext as _, Bounds, KeyBinding,
    TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use settings::SettingsStore;
use theme::ThemeRegistry;

pub use account::{AccountProvider, LocalAccount};
pub use assets::Assets;
pub use host::Host;
pub use sidebar::Sidebar;
pub use thread_store::ThreadStore;
pub use thread_view::{
    AUTOMATIC_COMPACTION, BreakdownRow, COMPACT_AT, COMPACT_NOW, COMPACTING, CONTEXT_UNAVAILABLE,
    FORK_INTRODUCTION, FORK_INTRODUCTION_TITLE, HIDE_CONTEXT_BREAKDOWN, SOFT_COMPACTION,
    ThreadView, VIEW_CONTEXT_BREAKDOWN, breakdown_rows, byte_size, percent, tokens, trigger_share,
    usage_description, used_share,
};
pub use vim_mode::set_vim_mode;
pub use window::TramaWindow;

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod app_actions {
    gpui::actions!(
        trama_app,
        [
            Quit,
            ToggleSidebar,
            /// Shows or hides the sidebar's thread history view (#217).
            ToggleThreadHistory,
            /// Creates a new thread without an associated project.
            NewEmptyThread,
            /// Shows or hides the right sidebar.
            ToggleRightSidebar,
            /// Shows or hides the conversation's saved text and notes.
            ToggleHighlightsPanel,
            /// Shows or hides the project panel.
            ToggleProjectPanel,
            /// Shows or hides the changes panel, showing the review diff when opening it.
            ToggleChangesPanel,
            /// Advances the review to the next comparison base in order.
            CycleDiffBase,
            /// Shows the introduction of a fork again ("Reset Fork Introduction", #142).
            ResetForkIntroduction,
            /// Opens Settings › LLM Providers, from the account menu or with ⌘, (#167, #228).
            OpenSettings,
            /// Opens the instance's settings file, which the Settings window does not show yet.
            OpenSettingsFile,
            /// Opens the key bindings, from the account menu or with ⌘/ (#167).
            OpenKeymap,
            FocusNextControl,
            FocusPreviousControl,
            /// Creates a new thread associated with the current project.
            NewThread,
            /// Adds a folder to Trama as a project.
            OpenProject,
            /// Moves the current thread to the archive.
            ArchiveThread,
            /// Renames the current thread.
            RenameThread,
            /// Toggles whether the current thread is pinned in the sidebar.
            ToggleThreadPinned,
            /// Toggles whether the current thread is bookmarked for finding later.
            ToggleThreadBookmarked,
            /// Marks the current thread as read or unread.
            ToggleThreadUnread,
            /// Opens or closes the command palette (#178).
            ToggleCommandPalette,
            /// Opens the file finder for the thread's worktrees.
            ToggleFileFinder,
        ]
    );
    // In the reference's `command_palette` namespace, as its keymap names them (#178).
    gpui::actions!(
        command_palette,
        [
            /// Searches all command palette categories.
            SearchAllPaletteItems,
            /// Searches only threads in the command palette.
            SearchPaletteThreads,
            /// Searches only commands in the command palette.
            SearchPaletteCommands,
            /// Searches only files in the command palette.
            SearchPaletteFiles,
            /// Switches the command palette between command search and Ask Trama.
            TogglePaletteAskMode,
        ]
    );
    // In the reference's `model_picker` namespace (#183).
    gpui::actions!(
        model_picker,
        [
            /// Moves focus between the source and model searches.
            ToggleModelPickerPane,
            /// Toggles the source pane and remembers the chosen layout.
            ToggleModelPickerSources,
        ]
    );
    gpui::actions!(
        inbox,
        [
            /// Shows or hides the notification inbox.
            ToggleInbox,
            ShowUnreadInboxNotifications,
            ShowAllInboxNotifications,
            /// Marks all active inbox notifications read.
            MarkAllInboxNotificationsRead,
            /// Opens the selected inbox notification's thread.
            OpenInboxNotification,
        ]
    );
    gpui::actions!(
        highlights,
        [
            /// Opens the selected highlight in the conversation.
            Open,
            /// Selects the first highlight of the panel.
            SelectFirst,
            /// Selects the last highlight of the panel.
            SelectLast,
            /// Selects the next highlight of the panel.
            SelectNext,
            /// Selects the previous highlight of the panel.
            SelectPrevious,
        ]
    );
    // In the reference's `editor` namespace, as its keymap names them (#177).
    gpui::actions!(
        editor,
        [
            /// Adds a comment to selected content, or starts a reply at the active comment.
            AddComment,
            /// Cancels the comment currently being composed.
            CancelComment,
            /// Requests submission of the comment at the cursor.
            SendComment,
            /// Requests routing the comment chain at the cursor to a new subthread.
            SendCommentToSubthread,
            /// Moves the pending comment at the cursor into a highlight note.
            TurnCommentIntoNote,
            /// Moves between the comment at the cursor and its other display instance.
            ViewComment,
        ]
    );
    gpui::actions!(
        markdown,
        [
            /// Moves from the diagram at the caret to its first node (#176).
            FocusMermaidDiagram,
            /// Focuses the next node of the diagram.
            NextMermaidNode,
            /// Focuses the previous node of the diagram.
            PreviousMermaidNode,
            /// Leaves the diagram's nodes.
            ExitMermaidDiagram,
        ]
    );
    gpui::actions!(
        thread_view,
        [
            /// Sends the draft: it opens a turn or enters the queue of the one running.
            SendMessage,
            /// Sends the draft to a new fork of the thread, which opens ("Send to Fork").
            SendMessageToFork,
            /// Cancels the turn under way.
            CancelGeneration,
            /// Opens the web link at the cursor in the transcript.
            OpenLinkAtCursor,
            /// Opens the subagent of the card at the cursor as the primary thread.
            OpenSubagentAsPrimary,
            /// Opens the subagent of the card at the cursor in a tab of the file pane (#210).
            OpenSubagentInTab,
            /// Takes the subthread of the tab to the main thread (#210).
            OpenAsPrimary,
            /// Create Inline Terminal: opens a shell in the transcript, in the thread's checkout.
            OpenInteractiveShell,
            /// Opens the picker for adding a project to the current thread.
            AddProject,
            /// Shares the current thread, or copies its join link if it is already shared. Waits
            /// for the account and server milestone (L137): its menu items stay grayed.
            ShareThread,
            /// Opens or closes the language model selector.
            ToggleModelSelector,
            /// Switches to the next favorite model.
            CycleFavoriteModels,
            /// Opens or closes the thinking effort selector.
            ToggleThinkingSelector,
            /// Switches to the next thinking effort level.
            CycleThinkingEffort,
            /// Keeps the selected text of the conversation as a highlight of the thread.
            HighlightSelection,
            /// Keeps the selected text of the conversation as a highlight, with a note.
            HighlightSelectionWithNote,
            /// Opens the mention picker at the caret.
            MentionPickerInvoke,
            /// Selects the next item of the mention picker.
            MentionPickerNext,
            /// Selects the previous item of the mention picker.
            MentionPickerPrev,
            /// Inserts the selected mention, or runs the selected command.
            MentionPickerConfirm,
            /// Inserts a selected skill and submits the composed message.
            MentionPickerConfirmAndSend,
            /// Closes the mention picker.
            MentionPickerCancel,
            /// Closes the mention picker before the editor moves the caret.
            MentionPickerDismissOnNav,
            SubmitRequestForm,
            FocusNextRequestField,
            FocusPreviousRequestField,
            /// Searches the composer forward from the caret, as Vim's `/`.
            ComposerSearch,
            /// Searches the composer backward from the caret, as Vim's `?`.
            ComposerSearchBackward,
            /// Repeats the last search of the composer, as Vim's `n`.
            ComposerNextMatch,
            /// Repeats the last search of the composer the other way, as Vim's `N`.
            ComposerPreviousMatch,
        ]
    );
}
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod pane_actions {
    // In the reference's `pane` namespace, as its keymap names them (#200).
    gpui::actions!(
        pane,
        [
            /// Closes the active file tab.
            CloseFile,
            /// Closes every file tab except the active one.
            CloseOtherTabs,
            /// Closes the file tabs left of the active one.
            CloseTabsToTheLeft,
            /// Closes the file tabs right of the active one.
            CloseTabsToTheRight,
            /// Closes every tab in the active file pane.
            CloseAllTabs,
            /// Toggles line numbers for plain and syntax-highlighted files.
            ToggleLineNumbers,
            /// Toggles soft wrapping for plain and syntax-highlighted files.
            ToggleSoftWrap,
            /// Colors the active file's text by the threads and commits that wrote it.
            ToggleAttributionHighlights,
            /// Opens the symbol outline for the active file.
            ToggleOutline,
            /// Switches file input between editing text and creating comments.
            ToggleCommentMode,
            /// Shows or hides comments in the active file or diff tab.
            ToggleCommentVisibility,
            /// Expands the file drawer to fill the window, hiding the thread column while
            /// preserving any splits; toggles back when zoomed.
            ToggleZoom,
            /// Splits the active file pane and opens the current item on the left.
            SplitPaneLeft,
            /// Splits the active file pane and opens the current item on the right.
            SplitPaneRight,
            /// Splits the active file pane and opens the current item above.
            SplitPaneUp,
            /// Splits the active file pane and opens the current item below.
            SplitPaneDown,
            /// Moves focus to the split neighbouring the active one on the left.
            ActivatePaneLeft,
            /// Moves focus to the split neighbouring the active one on the right.
            ActivatePaneRight,
            /// Moves focus to the split neighbouring the active one above.
            ActivatePaneUp,
            /// Moves focus to the split neighbouring the active one below.
            ActivatePaneDown,
        ]
    );
}
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod project_panel_actions {
    // In the reference's `project_panel` namespace, as its keymap names them (#199).
    gpui::actions!(
        project_panel,
        [
            /// Opens the selected file, or opens or closes the selected folder.
            Open,
            /// Selects the first entry of the project panel.
            SelectFirst,
            /// Selects the last entry of the project panel.
            SelectLast,
            /// Selects the next entry of the project panel.
            SelectNext,
            /// Selects the previous entry of the project panel.
            SelectPrev,
            /// Selects the next folder of the project panel.
            SelectNextDirectory,
            /// Selects the previous folder of the project panel.
            SelectPrevDirectory,
            /// Opens the selected folder, or steps into it when it is open.
            ExpandSelectedEntry,
            /// Closes the selected folder, or steps out to the folder above.
            CollapseSelectedEntry,
            /// Creates a new file in the selected folder, or beside the selected file.
            NewFile,
            /// Creates a new folder in the selected folder, or beside the selected file.
            NewDirectory,
            /// Renames the selected file or folder.
            Rename,
            /// Deletes the selected entry for good, after a confirmation.
            Delete,
            /// Shows the selected entry in the system's file manager.
            RevealInFileManager,
            /// Closes every folder of the tree but its root.
            CollapseAllEntries,
            /// Shows each folder of the selected folded row in its own row.
            UnfoldDirectory,
            /// Folds the selected folder with its single child folder in one row.
            FoldDirectory,
        ]
    );
}
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod changes_panel_actions {
    // In the reference's `changes_panel` namespace, as its keymap names them (#206).
    gpui::actions!(
        changes_panel,
        [
            /// Opens the selected file in the diff view, or toggles the selected directory's
            /// collapse state.
            Open,
            /// Selects the first entry of the changes panel.
            SelectFirst,
            /// Selects the last entry of the changes panel.
            SelectLast,
            /// Selects the next entry of the changes panel.
            SelectNext,
            /// Selects the previous entry of the changes panel.
            SelectPrev,
            /// Expands the selected entry, or steps into it when already expanded.
            ExpandSelectedEntry,
            /// Collapses the selected entry, or steps out to its parent when already collapsed.
            CollapseSelectedEntry,
        ]
    );
}
pub use changes_panel_actions::{
    CollapseSelectedEntry as CollapseSelectedChange, ExpandSelectedEntry as ExpandSelectedChange,
    Open as OpenChange, SelectFirst as SelectFirstChange, SelectLast as SelectLastChange,
    SelectNext as SelectNextChange, SelectPrev as SelectPrevChange,
};
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod diff_view_actions {
    // In the reference's `diff_view` namespace (#206).
    gpui::actions!(
        diff_view,
        [
            /// Moves the cursor to the first visible line of the next file.
            MoveToNextFile,
            /// Moves the cursor to the first visible line of the previous file.
            MoveToPreviousFile,
            /// Folds or unfolds the file containing the cursor.
            ToggleFold,
            /// Folds every file, or unfolds them all when every one is folded.
            ToggleFoldAll,
            /// Opens the file at the cursor in a file tab, at the corresponding live-buffer
            /// position.
            OpenFile,
            /// Expands the hidden runs above and below the excerpt that contains the cursor.
            ExpandExcerpts,
            /// Marks the file containing the cursor as seen or unseen.
            ToggleSeen,
            /// Marks every file as seen, or every one as unseen when all are seen.
            ToggleSeenAll,
        ]
    );
}
use app_actions::OpenLinkAtCursor;
pub use app_actions::{
    AddComment, CancelComment, SendComment, SendCommentToSubthread, TurnCommentIntoNote,
    ViewComment,
};
pub use app_actions::{
    AddProject, CancelGeneration, CycleDiffBase, ExitMermaidDiagram, FocusMermaidDiagram,
    HighlightSelection, HighlightSelectionWithNote, MarkAllInboxNotificationsRead,
    MentionPickerCancel, MentionPickerConfirm, MentionPickerConfirmAndSend, MentionPickerInvoke,
    MentionPickerNext, MentionPickerPrev, NewEmptyThread, NextMermaidNode, OpenAsPrimary,
    OpenInboxNotification, OpenInteractiveShell, OpenKeymap, OpenSettings, OpenSettingsFile,
    OpenSubagentAsPrimary, OpenSubagentInTab, PreviousMermaidNode, Quit, ResetForkIntroduction,
    SendMessage, SendMessageToFork, ShowAllInboxNotifications, ShowUnreadInboxNotifications,
    ToggleChangesPanel, ToggleHighlightsPanel, ToggleInbox, ToggleProjectPanel, ToggleRightSidebar,
    ToggleSidebar,
};
pub use app_actions::{
    ArchiveThread, NewThread, OpenProject, RenameThread, SearchAllPaletteItems,
    SearchPaletteCommands, SearchPaletteFiles, SearchPaletteThreads, ShareThread,
    ToggleCommandPalette, ToggleFileFinder, TogglePaletteAskMode, ToggleThreadBookmarked,
    ToggleThreadHistory, ToggleThreadPinned, ToggleThreadUnread,
};
use app_actions::{
    ComposerNextMatch, ComposerPreviousMatch, ComposerSearch, ComposerSearchBackward,
    FocusNextControl, FocusNextRequestField, FocusPreviousControl, FocusPreviousRequestField,
    MentionPickerDismissOnNav, SubmitRequestForm, ToggleModelSelector,
};
pub use app_actions::{
    CycleFavoriteModels, CycleThinkingEffort, ToggleModelPickerPane, ToggleModelPickerSources,
    ToggleThinkingSelector,
};
pub use app_actions::{
    Open as OpenHighlight, SelectFirst as SelectFirstHighlight, SelectLast as SelectLastHighlight,
    SelectNext as SelectNextHighlight, SelectPrevious as SelectPreviousHighlight,
};
pub use diff_view_actions::{
    ExpandExcerpts, MoveToNextFile as NextDiffFile, MoveToPreviousFile as PreviousDiffFile,
    OpenFile as OpenDiffFile, ToggleFold as ToggleDiffFileFold,
    ToggleFoldAll as ToggleDiffFileFolds, ToggleSeen as ToggleDiffFileSeen,
    ToggleSeenAll as ToggleDiffFilesSeen,
};
/// Focuses the split at a zero-based index (#201).
///
/// Counted left to right, top to bottom, or clones the active split to its right when that index
/// is absent. Bound window-wide rather than inside the file pane, as the reference's.
#[expect(
    clippy::unsafe_derive_deserialize,
    reason = "the `unsafe` is in the code GPUI's `Action` derive generates"
)]
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    serde::Deserialize,
    gpui::private::schemars::JsonSchema,
    gpui::Action,
)]
#[schemars(crate = "gpui::private::schemars")]
#[action(namespace = pane)]
pub struct ActivatePane(pub usize);

pub use pane_actions::{
    ActivatePaneDown, ActivatePaneLeft, ActivatePaneRight, ActivatePaneUp, CloseAllTabs, CloseFile,
    CloseOtherTabs, CloseTabsToTheLeft, CloseTabsToTheRight, SplitPaneDown, SplitPaneLeft,
    SplitPaneRight, SplitPaneUp, ToggleAttributionHighlights, ToggleCommentMode,
    ToggleCommentVisibility, ToggleLineNumbers, ToggleOutline, ToggleSoftWrap, ToggleZoom,
};
pub use project_panel_actions::{
    CollapseAllEntries, CollapseSelectedEntry, Delete as DeleteEntry, ExpandSelectedEntry,
    FoldDirectory, NewDirectory, NewFile, Open as OpenProjectEntry, Rename as RenameEntry,
    RevealInFileManager, SelectFirst as SelectFirstEntry, SelectLast as SelectLastEntry,
    SelectNext as SelectNextEntry, SelectNextDirectory, SelectPrev as SelectPrevEntry,
    SelectPrevDirectory, UnfoldDirectory,
};
/// Zed registers these with the reference's `project_panel::` names as aliases.
pub use zed_actions::workspace::{CopyPath, CopyRelativePath, OpenWithSystem};

/// Any error of the app's start-up.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Sets up the Zed crates the app uses: settings, the theme, fonts, the editor and key bindings.
pub fn init(cx: &mut App) -> Result<(), Error> {
    settings::init(cx);
    // Before the theme starts, so the first theme already reads them.
    let parsed = cx.update_global(|store: &mut SettingsStore, cx| {
        store.set_user_settings(style::SETTINGS, cx)
    });
    parsed.result()?;
    theme_settings::init(theme::LoadThemes::JustBase, cx);
    theme_settings::load_user_theme(&ThemeRegistry::global(cx), style::THEME)
        .map_err(|error| -> Error { error.into() })?;
    theme_settings::reload_theme(cx);
    release_channel::init(semver::Version::new(0, 1, 0), cx);
    editor::init(cx);
    languages::init(cx);
    vim_mode::init(cx);
    load_fonts(cx)?;
    cx.on_action(|_: &Quit, cx| cx.quit());
    bind_keys(false, cx);
    Ok(())
}

/// Loads the embedded fonts from the assets directly, so it works without the app's asset
/// source too, as in the GPUI test context.
fn load_fonts(cx: &App) -> Result<(), Error> {
    let mut fonts = Vec::new();
    for path in assets::Assets.list("fonts")? {
        if path.ends_with(".ttf")
            && let Some(font) = assets::Assets.load(&path)?
        {
            fonts.push(font);
        }
    }
    cx.text_system().add_fonts(fonts)?;
    Ok(())
}

/// Binds the app's keys, with Zed's Vim keys when Vim mode is on (#154). The Vim keys come after
/// the editing keys, which they replace in normal mode, and before the app's own, so ⌘↩ still
/// sends and the pickers keep their keys. The person's `keymap.json` comes last, so its keys win
/// (#180).
pub(crate) fn bind_keys(vim: bool, cx: &mut App) {
    let mut bindings = editing_bindings();
    if vim {
        bindings.extend(vim_mode::key_bindings(cx));
        // Vim's ⎋ in normal mode stays in the editor; the composer's comes first, and leaves ⎋ to
        // Vim when there is no turn or edit to cancel.
        bindings.push(KeyBinding::new(
            "escape",
            CancelGeneration,
            Some("ThreadView > Editor && vim_mode == normal"),
        ));
    }
    bindings.extend(app_bindings());
    bindings.extend(llm_onboarding::key_bindings());
    bindings.extend(settings_window::key_bindings());
    bindings.extend(user_menu_bindings());
    bindings.extend(palette_bindings());
    bindings.extend(thread_bindings());
    bindings.extend(sidebar_bindings());
    bindings.extend(composer_selector_bindings());
    // Last, so ↩ in these fields does not send the draft, whatever key sends it.
    bindings.extend([
        KeyBinding::new("enter", menu::Confirm, Some("VimSearch > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("VimSearch > Editor")),
        // The menus with a search field (#160): the keys move over their rows.
        KeyBinding::new("up", menu::SelectPrevious, Some("SearchMenu > Editor")),
        KeyBinding::new("down", menu::SelectNext, Some("SearchMenu > Editor")),
        KeyBinding::new("enter", menu::Confirm, Some("SearchMenu > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("SearchMenu > Editor")),
        // The command palette's field (#178), as the reference's `CommandPalette` context.
        KeyBinding::new("up", menu::SelectPrevious, Some("CommandPalette > Editor")),
        KeyBinding::new("down", menu::SelectNext, Some("CommandPalette > Editor")),
        KeyBinding::new("enter", menu::Confirm, Some("CommandPalette > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("CommandPalette > Editor")),
        KeyBinding::new("tab", TogglePaletteAskMode, Some("CommandPalette > Editor")),
        KeyBinding::new(
            "tab",
            FocusNextControl,
            Some("PaletteMissingModel > Editor"),
        ),
        KeyBinding::new("tab", FocusPreviousControl, Some("PaletteProviderWarning")),
        KeyBinding::new(
            "shift-tab",
            FocusPreviousControl,
            Some("PaletteProviderWarning"),
        ),
        KeyBinding::new("enter", menu::Confirm, Some("PaletteProviderWarning")),
        KeyBinding::new("escape", menu::Cancel, Some("PaletteProviderWarning")),
        // The diagram at the caret (#176), as the reference's `MermaidDiagram` and `MermaidNode`
        // contexts: after the send keys and ⎋'s cancel, so they win on a diagram.
        KeyBinding::new(
            "enter",
            FocusMermaidDiagram,
            Some("Editor && MermaidDiagram"),
        ),
        KeyBinding::new("tab", NextMermaidNode, Some("Editor && MermaidNode")),
        KeyBinding::new(
            "shift-tab",
            PreviousMermaidNode,
            Some("Editor && MermaidNode"),
        ),
        KeyBinding::new("escape", ExitMermaidDiagram, Some("Editor && MermaidNode")),
    ]);
    bindings.extend(comment_bindings());
    bindings.extend(file_pane_bindings());
    // Last, so the "Ask Trama" button shows ⌘0, as the reference's, and not the field's ⇥.
    bindings.push(KeyBinding::new(
        secondary("cmd-0", "ctrl-0"),
        TogglePaletteAskMode,
        Some(command_palette::KEY_CONTEXT),
    ));
    bindings.extend(keymap::bindings(cx));
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

/// The editors' keys, which Vim's replace in normal mode, and ⎋, which cancels the turn or the
/// edit of an earlier prompt.
fn editing_bindings() -> Vec<KeyBinding> {
    use editor::actions::{
        Backspace, Backtab, Copy, Cut, Delete, MoveLeft, MoveRight, Newline, Paste, Redo,
        SelectAll, SelectLeft, SelectRight, Tab, Undo,
    };
    use zed_actions::editor::{MoveDown, MoveUp};
    let editor = Some("Editor");
    vec![
        KeyBinding::new("enter", Newline, editor),
        KeyBinding::new("backspace", Backspace, editor),
        KeyBinding::new("delete", Delete, editor),
        KeyBinding::new("left", MoveLeft, editor),
        KeyBinding::new("right", MoveRight, editor),
        KeyBinding::new("up", MoveUp, editor),
        KeyBinding::new("down", MoveDown, editor),
        KeyBinding::new("shift-left", SelectLeft, editor),
        KeyBinding::new("shift-right", SelectRight, editor),
        KeyBinding::new(secondary("cmd-a", "ctrl-a"), SelectAll, editor),
        KeyBinding::new(secondary("cmd-z", "ctrl-z"), Undo, editor),
        KeyBinding::new(secondary("cmd-shift-z", "ctrl-shift-z"), Redo, editor),
        KeyBinding::new(secondary("cmd-c", "ctrl-c"), Copy, editor),
        KeyBinding::new(secondary("cmd-x", "ctrl-x"), Cut, editor),
        KeyBinding::new(secondary("cmd-v", "ctrl-v"), Paste, editor),
        KeyBinding::new("shift-enter", Newline, editor),
        // ⇥ and ⇧⇥ indent in the composer. The transcript routes them to focus navigation
        // when the caret sits in a read-only excerpt (#180).
        KeyBinding::new("tab", Tab, Some("ThreadView > Editor")),
        KeyBinding::new("shift-tab", Backtab, Some("ThreadView > Editor")),
        KeyBinding::new("escape", CancelGeneration, Some("ThreadView > Editor")),
    ]
}

/// The keys of the comment being written on the transcript (#177), as the reference's: the send
/// keys send it, the fork keys send it to a fork and ⎋ cancels it. Last, so they win over the
/// composer's in the comment's editor.
fn comment_bindings() -> Vec<KeyBinding> {
    use thread_view::{
        COMMENT_CONTEXT, COMMENT_SENDS_WITH_ENTER, COMMENT_SENDS_WITH_MODIFIER,
        PENDING_ITEM_CONTEXT,
    };
    let with_modifier = format!("{COMMENT_SENDS_WITH_MODIFIER} > Editor");
    let with_enter = format!("{COMMENT_SENDS_WITH_ENTER} > Editor");
    let item_with_modifier = format!("{PENDING_ITEM_CONTEXT} && {COMMENT_SENDS_WITH_MODIFIER}");
    let item_with_enter = format!("{PENDING_ITEM_CONTEXT} && {COMMENT_SENDS_WITH_ENTER}");
    vec![
        // ⌥⌘M, as the reference's in its "Text editor" context.
        KeyBinding::new(
            secondary("alt-cmd-m", "alt-ctrl-m"),
            AddComment,
            Some(thread_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            composer_settings::send_keys(),
            SendComment,
            Some(&with_modifier),
        ),
        KeyBinding::new(
            composer_settings::fork_keys(),
            SendCommentToSubthread,
            Some(&with_modifier),
        ),
        KeyBinding::new("enter", SendComment, Some(&with_enter)),
        KeyBinding::new(
            composer_settings::send_keys(),
            SendCommentToSubthread,
            Some(&with_enter),
        ),
        KeyBinding::new(
            "escape",
            CancelComment,
            Some(&format!("{COMMENT_CONTEXT} > Editor")),
        ),
        // An item of the stack of the comments not sent (#196), as the comment's card.
        KeyBinding::new(
            composer_settings::send_keys(),
            SendComment,
            Some(&item_with_modifier),
        ),
        KeyBinding::new(
            composer_settings::fork_keys(),
            SendCommentToSubthread,
            Some(&item_with_modifier),
        ),
        KeyBinding::new("enter", SendComment, Some(&item_with_enter)),
        KeyBinding::new(
            composer_settings::send_keys(),
            SendCommentToSubthread,
            Some(&item_with_enter),
        ),
        KeyBinding::new("escape", CancelComment, Some(PENDING_ITEM_CONTEXT)),
        KeyBinding::new("alt-enter", ViewComment, Some(PENDING_ITEM_CONTEXT)),
    ]
}

/// The file pane's keys (#200), as the reference's in its `FileViewer` context, and the search
/// field's. After the window's, so ⌘W closes the tab inside the pane and archives the thread
/// outside it.
fn file_pane_bindings() -> Vec<KeyBinding> {
    use file_tab::{Find, FindNext, FindPrevious, UseSelectionForFind};
    let viewer = Some(file_pane::FILE_VIEWER_CONTEXT);
    let field = format!("{} > Editor", file_tab::SEARCH_BAR_CONTEXT);
    let command = format!("{} > Editor", file_tab::VIM_COMMAND_CONTEXT);
    // Without Vim, or in its insert mode: in normal mode the keys are Vim's (#204).
    let editor = format!(
        "{} > Editor && (!vim_mode || vim_mode == insert)",
        file_tab::FILE_EDITOR_CONTEXT
    );
    let mut bindings = vec![
        KeyBinding::new(secondary("cmd-w", "ctrl-w"), CloseFile, viewer),
        KeyBinding::new(secondary("alt-cmd-t", "alt-ctrl-t"), CloseOtherTabs, viewer),
        KeyBinding::new(secondary("cmd-;", "ctrl-;"), ToggleLineNumbers, viewer),
        KeyBinding::new("alt-z", ToggleSoftWrap, viewer),
        // The comments of a file or the diff (#208), as the reference's.
        KeyBinding::new(
            secondary("cmd-alt-c", "ctrl-alt-c"),
            ToggleCommentMode,
            viewer,
        ),
        KeyBinding::new(
            secondary("cmd-alt-v", "ctrl-alt-v"),
            ToggleCommentVisibility,
            viewer,
        ),
        KeyBinding::new(
            secondary("alt-cmd-m", "alt-ctrl-m"),
            AddComment,
            Some(file_tab::FILE_EDITOR_CONTEXT),
        ),
        KeyBinding::new(
            secondary("alt-cmd-m", "alt-ctrl-m"),
            AddComment,
            Some(diff_tab::DIFF_VIEW_CONTEXT),
        ),
        KeyBinding::new(
            secondary("cmd-shift-o", "ctrl-shift-o"),
            ToggleOutline,
            viewer,
        ),
        KeyBinding::new(secondary("cmd-f", "ctrl-f"), Find, viewer),
        KeyBinding::new(secondary("cmd-g", "ctrl-g"), FindNext, viewer),
        KeyBinding::new(
            secondary("cmd-shift-g", "ctrl-shift-g"),
            FindPrevious,
            viewer,
        ),
        KeyBinding::new(secondary("cmd-e", "ctrl-e"), UseSelectionForFind, viewer),
        KeyBinding::new("shift-escape", ToggleZoom, viewer),
        KeyBinding::new(
            secondary("cmd-shift-k cmd-left", "ctrl-shift-k ctrl-left"),
            ActivatePaneLeft,
            viewer,
        ),
        KeyBinding::new(
            secondary("cmd-shift-k cmd-right", "ctrl-shift-k ctrl-right"),
            ActivatePaneRight,
            viewer,
        ),
        KeyBinding::new(
            secondary("cmd-shift-k cmd-up", "ctrl-shift-k ctrl-up"),
            ActivatePaneUp,
            viewer,
        ),
        KeyBinding::new(
            secondary("cmd-shift-k cmd-down", "ctrl-shift-k ctrl-down"),
            ActivatePaneDown,
            viewer,
        ),
        // ⇥ and ⇧⇥ move a Markdown list item, and indent elsewhere (#202).
        KeyBinding::new("tab", file_tab::IndentListItem, Some(&editor)),
        KeyBinding::new("shift-tab", file_tab::OutdentListItem, Some(&editor)),
        // ↩ continues a Markdown list or quote (#202).
        KeyBinding::new("enter", file_tab::InsertNewline, Some(&editor)),
        KeyBinding::new("enter", menu::Confirm, Some(&field)),
        KeyBinding::new("shift-enter", FindPrevious, Some(&field)),
        KeyBinding::new("escape", menu::Cancel, Some(&field)),
        // Vim's command line in a file tab (#204).
        KeyBinding::new("enter", menu::Confirm, Some(&command)),
        KeyBinding::new("escape", menu::Cancel, Some(&command)),
    ];
    // ⌘2 to ⌘9 focus the splits from anywhere in the window, as the reference's
    // `bind_column_focus_key_bindings`: ⌘2 the first one.
    let keys = if cfg!(target_os = "macos") {
        [
            "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
        ]
    } else {
        [
            "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9",
        ]
    };
    bindings.extend(
        keys.into_iter()
            .enumerate()
            .map(|(index, keys)| KeyBinding::new(keys, ActivatePane(index), Some("TramaWindow"))),
    );
    bindings
}

/// The diff tab's context while no comment is being written, as the reference's.
const DIFF_VIEW_NOT_COMMENTING: &str = "DiffView && !CommentCursor";

/// The Changes panel's keys, as the reference's in its `ChangesPanel` context, and the diff tab's,
/// as the reference's in its `DiffView` context (#206).
fn changes_bindings() -> Vec<KeyBinding> {
    let panel = Some(changes_panel::CHANGES_PANEL_CONTEXT);
    let diff = Some(diff_tab::DIFF_VIEW_CONTEXT);
    // In a comment's card the keys are the comment's, as the reference's `CommentCursor` (#208).
    let not_commenting = Some(DIFF_VIEW_NOT_COMMENTING);
    vec![
        KeyBinding::new("up", SelectPrevChange, panel),
        KeyBinding::new("ctrl-p", SelectPrevChange, panel),
        KeyBinding::new("down", SelectNextChange, panel),
        KeyBinding::new("ctrl-n", SelectNextChange, panel),
        KeyBinding::new("home", SelectFirstChange, panel),
        KeyBinding::new("end", SelectLastChange, panel),
        KeyBinding::new("left", CollapseSelectedChange, panel),
        KeyBinding::new("right", ExpandSelectedChange, panel),
        KeyBinding::new("enter", OpenChange, panel),
        KeyBinding::new("escape", menu::Cancel, panel),
        KeyBinding::new("up", zed_actions::editor::MoveUp, diff),
        KeyBinding::new("down", zed_actions::editor::MoveDown, diff),
        KeyBinding::new(
            "shift-up",
            editor::actions::SelectUp,
            Some(DIFF_VIEW_NOT_COMMENTING),
        ),
        KeyBinding::new(
            "shift-down",
            editor::actions::SelectDown,
            Some(DIFF_VIEW_NOT_COMMENTING),
        ),
        KeyBinding::new(secondary("cmd-]", "ctrl-]"), NextDiffFile, diff),
        KeyBinding::new(secondary("cmd-[", "ctrl-["), PreviousDiffFile, diff),
        KeyBinding::new("tab", ToggleDiffFileFold, not_commenting),
        KeyBinding::new("shift-tab", ToggleDiffFileFolds, not_commenting),
        KeyBinding::new(
            "enter",
            ToggleDiffFileFold,
            Some("DiffView && FoldedCursor"),
        ),
        KeyBinding::new("shift-enter", ExpandExcerpts, not_commenting),
        KeyBinding::new("alt-enter", OpenDiffFile, not_commenting),
        KeyBinding::new(
            secondary("cmd-alt-y", "ctrl-alt-y"),
            ToggleDiffFileSeen,
            Some(DIFF_VIEW_NOT_COMMENTING),
        ),
        KeyBinding::new(
            secondary("cmd-shift-y", "ctrl-shift-y"),
            ToggleDiffFilesSeen,
            Some(DIFF_VIEW_NOT_COMMENTING),
        ),
        KeyBinding::new("alt-tab", CycleDiffBase, diff),
    ]
}

/// The context of the Project panel's keys while no entry is being named.
const PROJECT_PANEL: &str = "ProjectPanel && !editing";

/// The Project panel's keys, as the reference's in its `ProjectPanel && !editing` context (§4.6 of
/// `m6-reference-panes.md`).
fn project_panel_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("up", SelectPrevEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("ctrl-p", SelectPrevEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("down", SelectNextEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("ctrl-n", SelectNextEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("home", SelectFirstEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("end", SelectLastEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("left", CollapseSelectedEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("right", ExpandSelectedEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("ctrl-up", SelectPrevDirectory, Some(PROJECT_PANEL)),
        KeyBinding::new("ctrl-down", SelectNextDirectory, Some(PROJECT_PANEL)),
        KeyBinding::new("enter", OpenProjectEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("f2", RenameEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("backspace", DeleteEntry, Some(PROJECT_PANEL)),
        KeyBinding::new("delete", DeleteEntry, Some(PROJECT_PANEL)),
        KeyBinding::new(
            secondary("cmd-backspace", "ctrl-backspace"),
            DeleteEntry,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new(
            secondary("cmd-delete", "ctrl-delete"),
            DeleteEntry,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new(
            secondary("cmd-alt-backspace", "shift-delete"),
            DeleteEntry,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new(
            secondary("cmd-alt-c", "ctrl-alt-c"),
            CopyPath,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new(
            secondary("cmd-alt-shift-c", "ctrl-alt-shift-c"),
            CopyRelativePath,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new(
            secondary("cmd-alt-r", "ctrl-alt-r"),
            RevealInFileManager,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new(
            secondary("cmd-alt-w", "ctrl-alt-w"),
            CollapseAllEntries,
            Some(PROJECT_PANEL),
        ),
        KeyBinding::new("enter", menu::Confirm, Some(PROJECT_PANEL_EDITOR)),
        KeyBinding::new("escape", menu::Cancel, Some(PROJECT_PANEL_EDITOR)),
    ]
}

/// The context of the field that names a new entry or renames one.
const PROJECT_PANEL_EDITOR: &str = "ProjectPanel > Editor";

fn app_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new(secondary("cmd-q", "ctrl-q"), Quit, None),
        KeyBinding::new("tab", FocusNextControl, Some("TramaWindow")),
        KeyBinding::new("shift-tab", FocusPreviousControl, Some("TramaWindow")),
        KeyBinding::new(
            secondary("cmd-b", "ctrl-b"),
            ToggleSidebar,
            Some("TramaWindow"),
        ),
        // As the reference's `NewEmptyThread` (#155).
        KeyBinding::new(
            secondary("cmd-shift-n", "ctrl-shift-n"),
            NewEmptyThread,
            Some("TramaWindow"),
        ),
        // The reference's "Toggle Right-Side Drawer" (#149).
        KeyBinding::new(
            secondary("cmd-r", "ctrl-r"),
            ToggleRightSidebar,
            Some("TramaWindow"),
        ),
        // The inbox's keys, as the reference's in its `Inbox` context (#152).
        KeyBinding::new(
            secondary("cmd-shift-r", "ctrl-shift-r"),
            MarkAllInboxNotificationsRead,
            Some("Inbox"),
        ),
        KeyBinding::new(
            secondary("cmd-1", "ctrl-1"),
            ShowUnreadInboxNotifications,
            Some("Inbox"),
        ),
        KeyBinding::new(
            secondary("cmd-2", "ctrl-2"),
            ShowAllInboxNotifications,
            Some("Inbox"),
        ),
        KeyBinding::new("escape", menu::Cancel, Some("Inbox")),
        // The selected notification (#160): ↑ and ↓ move it, ↩ and ⌘↩ open it.
        KeyBinding::new("down", menu::SelectNext, Some("Inbox")),
        KeyBinding::new("up", menu::SelectPrevious, Some("Inbox")),
        KeyBinding::new("enter", menu::Confirm, Some("Inbox")),
        KeyBinding::new(
            secondary("cmd-enter", "ctrl-enter"),
            OpenInboxNotification,
            Some("Inbox"),
        ),
        // After the editor's own, so they win in the composer (L39): the modifier sends, or ↩ does.
        KeyBinding::new(
            composer_settings::send_keys(),
            SendMessage,
            Some("SendMessageWithModifier > Editor"),
        ),
        KeyBinding::new("enter", SendMessage, Some("SendMessageWithEnter > Editor")),
        // Send to Fork: the send keys with ⇧, or the modifier when ↩ sends (L39).
        KeyBinding::new(
            composer_settings::fork_keys(),
            SendMessageToFork,
            Some("SendMessageWithModifier > Editor"),
        ),
        KeyBinding::new(
            composer_settings::send_keys(),
            SendMessageToFork,
            Some("SendMessageWithEnter > Editor"),
        ),
        // "Add Project to Thread", as the reference's in its `ThreadView` context (#150).
        KeyBinding::new(
            secondary("cmd-shift-a", "ctrl-shift-a"),
            AddProject,
            Some("ThreadView"),
        ),
        KeyBinding::new("enter", SubmitRequestForm, Some("RequestForm > Editor")),
        KeyBinding::new("tab", FocusNextRequestField, Some("RequestForm > Editor")),
        KeyBinding::new(
            "shift-tab",
            FocusPreviousRequestField,
            Some("RequestForm > Editor"),
        ),
        // The title typed in the row of the thread being renamed (#143).
        KeyBinding::new("enter", menu::Confirm, Some("ThreadRename > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("ThreadRename > Editor")),
        // The Highlights panel's keys, as the reference's in its `HighlightsPanel` context (#160).
        KeyBinding::new("enter", OpenHighlight, Some("HighlightsPanel")),
        KeyBinding::new("home", SelectFirstHighlight, Some("HighlightsPanel")),
        KeyBinding::new("end", SelectLastHighlight, Some("HighlightsPanel")),
        KeyBinding::new("down", SelectNextHighlight, Some("HighlightsPanel")),
        KeyBinding::new("ctrl-n", SelectNextHighlight, Some("HighlightsPanel")),
        KeyBinding::new("up", SelectPreviousHighlight, Some("HighlightsPanel")),
        KeyBinding::new("ctrl-p", SelectPreviousHighlight, Some("HighlightsPanel")),
        // The name typed for a project in its row ("Rename in Sidebar", #160).
        KeyBinding::new("enter", menu::Confirm, Some("ProjectRename > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("ProjectRename > Editor")),
        // The note typed for a new highlight (#149).
        KeyBinding::new("enter", menu::Confirm, Some("HighlightNote > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("HighlightNote > Editor")),
        // The address typed in the modal of "Clone Git Project…" (#216).
        KeyBinding::new("enter", menu::Confirm, Some("CloneUrl > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("CloneUrl > Editor")),
        // The name typed in the tag manager (#145).
        KeyBinding::new("enter", menu::Confirm, Some("TagName > Editor")),
        KeyBinding::new("escape", menu::Cancel, Some("TagName > Editor")),
        KeyBinding::new("down", menu::SelectNext, Some("menu")),
        KeyBinding::new("up", menu::SelectPrevious, Some("menu")),
        KeyBinding::new("enter", menu::Confirm, Some("menu")),
        KeyBinding::new("escape", menu::Cancel, Some("menu")),
    ];
    bindings.extend(project_panel_bindings());
    bindings.extend(changes_bindings());
    // Last, so they win in the composer while the picker has items.
    bindings.extend(picker_bindings());
    bindings
}

/// The command palette's keys (#178), as the reference's: ⌘K and ⌃K (`ToggleCommandPalette`), ⇧⌘P
/// ("Command Palette…"), the quick actions' ⌘N, ⌘O and ⌘W, and inside it ⌘1 to ⌘4 for the tabs and
/// ⌘0 for the Ask mode.
fn palette_bindings() -> Vec<KeyBinding> {
    let window = Some("TramaWindow");
    let palette = Some(command_palette::KEY_CONTEXT);
    vec![
        KeyBinding::new(secondary("cmd-k", "ctrl-k"), ToggleCommandPalette, window),
        KeyBinding::new("ctrl-k", ToggleCommandPalette, window),
        KeyBinding::new(
            secondary("cmd-shift-p", "ctrl-shift-p"),
            ToggleCommandPalette,
            window,
        ),
        KeyBinding::new(secondary("cmd-n", "ctrl-n"), NewThread, window),
        KeyBinding::new(secondary("cmd-o", "ctrl-o"), OpenProject, window),
        KeyBinding::new(secondary("cmd-w", "ctrl-w"), ArchiveThread, window),
        KeyBinding::new(secondary("cmd-1", "ctrl-1"), SearchAllPaletteItems, palette),
        KeyBinding::new(secondary("cmd-2", "ctrl-2"), SearchPaletteThreads, palette),
        KeyBinding::new(secondary("cmd-3", "ctrl-3"), SearchPaletteCommands, palette),
        KeyBinding::new(secondary("cmd-4", "ctrl-4"), SearchPaletteFiles, palette),
    ]
}

/// The keys of the open thread that the thread's menu shows (#215), as the reference's: ⇧⌘S
/// shares it (`rkb:1562`; grayed until the server, L137), F2 renames it (only the reference's menu
/// shows it), ⌥⌘P pins it (`rkb:3957`), ⌘D bookmarks it (`rkb:3961`) and ⇧⌘U marks it read or
/// unread (`rkb:1789`). Pin and bookmark yield to the focused terminal.
fn thread_bindings() -> [KeyBinding; 5] {
    let window = Some("TramaWindow");
    let outside_terminal = Some("TramaWindow && !InlineTerminal");
    [
        KeyBinding::new(
            secondary("cmd-shift-s", "ctrl-shift-s"),
            ShareThread,
            window,
        ),
        KeyBinding::new("f2", RenameThread, window),
        KeyBinding::new(
            secondary("cmd-alt-p", "ctrl-alt-p"),
            ToggleThreadPinned,
            outside_terminal,
        ),
        KeyBinding::new(
            secondary("cmd-d", "ctrl-d"),
            ToggleThreadBookmarked,
            outside_terminal,
        ),
        KeyBinding::new(
            secondary("cmd-shift-u", "ctrl-shift-u"),
            ToggleThreadUnread,
            window,
        ),
    ]
}

/// The key of the sidebar's History view (#217), as the reference's: ⌘Y (`ToggleThreadHistory`).
fn sidebar_bindings() -> [KeyBinding; 1] {
    [KeyBinding::new(
        secondary("cmd-y", "ctrl-y"),
        ToggleThreadHistory,
        Some("TramaWindow"),
    )]
}

/// The account menu's Settings and Keymap (#167), which work with the menu closed too.
fn user_menu_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new(
            secondary("cmd-,", "ctrl-,"),
            OpenSettings,
            Some("TramaWindow"),
        ),
        KeyBinding::new(
            secondary("cmd-/", "ctrl-/"),
            OpenKeymap,
            Some("TramaWindow"),
        ),
    ]
}

fn composer_selector_bindings() -> [KeyBinding; 15] {
    let picker = Some("ModelPicker > Editor");
    [
        KeyBinding::new(
            secondary("cmd-alt-/", "ctrl-alt-/"),
            ToggleModelSelector,
            Some("ThreadView"),
        ),
        KeyBinding::new("alt-tab", CycleFavoriteModels, Some("ThreadView")),
        KeyBinding::new(
            secondary("cmd-alt-'", "ctrl-alt-'"),
            ToggleThinkingSelector,
            Some("ThreadView"),
        ),
        KeyBinding::new("ctrl-'", CycleThinkingEffort, Some("ThreadView")),
        KeyBinding::new("tab", ToggleModelPickerPane, picker),
        KeyBinding::new("shift-tab", ToggleModelPickerPane, picker),
        KeyBinding::new(
            secondary("cmd-b", "ctrl-b"),
            ToggleModelPickerSources,
            Some("ModelPicker"),
        ),
        KeyBinding::new("up", menu::SelectPrevious, picker),
        KeyBinding::new("down", menu::SelectNext, picker),
        KeyBinding::new("enter", menu::Confirm, picker),
        KeyBinding::new("escape", menu::Cancel, picker),
        // ⌥↩ follows the comment or subagent at the caret.
        KeyBinding::new("alt-enter", ViewComment, Some("ThreadView > Editor")),
        // ⌥⇧↩ opens the subagent at the caret in a tab, as the reference's (#210, L83).
        KeyBinding::new(
            "alt-shift-enter",
            OpenSubagentInTab,
            Some("ThreadView > Editor"),
        ),
        KeyBinding::new(
            secondary("cmd-enter", "ctrl-enter"),
            OpenAsPrimary,
            Some(crate::subthread_tab::SUBAGENT_TAB_CONTEXT),
        ),
        KeyBinding::new(
            secondary("cmd-alt-enter", "ctrl-alt-enter"),
            OpenAsPrimary,
            Some(crate::subthread_tab::SUBTHREAD_TAB_CONTEXT),
        ),
    ]
}

/// The mention picker's keys, as the reference's (#147).
fn picker_bindings() -> Vec<KeyBinding> {
    let picker = Some("MentionPickerOpen > Editor");
    vec![
        KeyBinding::new(
            "ctrl-space",
            MentionPickerInvoke,
            Some("ThreadView > Editor"),
        ),
        KeyBinding::new("up", MentionPickerPrev, picker),
        KeyBinding::new("ctrl-p", MentionPickerPrev, picker),
        KeyBinding::new("down", MentionPickerNext, picker),
        KeyBinding::new("ctrl-n", MentionPickerNext, picker),
        KeyBinding::new(
            composer_settings::send_keys(),
            MentionPickerConfirmAndSend,
            Some("MentionPickerOpen && SendMessageWithModifier > Editor"),
        ),
        KeyBinding::new("enter", MentionPickerConfirm, picker),
        KeyBinding::new("tab", MentionPickerConfirm, picker),
        KeyBinding::new("escape", MentionPickerCancel, picker),
        KeyBinding::new("left", MentionPickerDismissOnNav, picker),
        KeyBinding::new("right", MentionPickerDismissOnNav, picker),
    ]
}

/// The keys with ⌘ on macOS, or with Ctrl elsewhere.
const fn secondary(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// The options of the main window: the traffic lights inside the sidebar's title bar, with no
/// title bar of the system.
pub fn window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Trama".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.), px(11.))),
        }),
        ..WindowOptions::default()
    }
}

/// Opens the main window on the host's instance, for the person of the account.
pub fn open_window(
    host: Arc<Host>,
    account: Arc<dyn AccountProvider>,
    cx: &mut App,
) -> Result<WindowHandle<TramaWindow>, Error> {
    let options = window_options(cx);
    let window = cx.open_window(options, |window, cx| {
        theme_settings::setup_ui_font(window, cx);
        cx.new(|cx| {
            let mut trama = TramaWindow::new(host, account, window, cx);
            // The first opening shows the onboarding (#214).
            trama.show_onboarding_on_first_open(window, cx);
            trama
        })
    })?;
    Ok(window)
}
