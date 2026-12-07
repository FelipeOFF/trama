//! The Vim mode of the file editor (#204, L38): with `vim_mode` on, Zed's Vim takes the tab's
//! editor, as the composer's. `/` and `?` search through the tab's search bar (#200), forward
//! and backward from the caret: the caret follows the query as it is typed, ↩ leaves it on the
//! match with the bar open and the keys back in the file, and ⎋ closes the bar and puts it back.
//! `n` repeats the last search and `N` repeats it the other way, around the ends; an empty query
//! repeats the last one. `:` opens Vim's command line: the editor saves itself (L139), so `:w`
//! has nothing to do, `:q`, `:wq` and `:x` close the tab, as `ZZ` and `ZQ`, and `:` with a
//! number goes to that line. A search that finds nothing says "Pattern not found", as the
//! composer's, until the person goes on in the file.
//!
//! Zed's Vim searches and runs its commands through a workspace, which the app has not, so the
//! app binds the same keys to the tab. The reference has no Vim mode.

use std::ops::Range;

use editor::{Anchor, Editor, ToOffset as _};
use gpui::{Action as _, Entity, Focusable as _};
use ui::prelude::*;

use super::{Content, FileTab, find};
use crate::style::{self, color};
use crate::thread_view::{PATTERN_NOT_FOUND, vim_message};

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod actions {
    gpui::actions!(
        trama_app,
        [
            /// Searches the file forward from the caret, as Vim's `/`.
            FileVimSearch,
            /// Searches the file backward from the caret, as Vim's `?`.
            FileVimSearchBackward,
            /// Repeats the last search of the file, as Vim's `n`.
            FileVimNextMatch,
            /// Repeats the last search of the file the other way, as Vim's `N`.
            FileVimPreviousMatch,
            /// Opens the command line of the file, as Vim's `:`.
            FileVimCommand,
        ]
    );
}
pub use actions::{
    FileVimCommand, FileVimNextMatch, FileVimPreviousMatch, FileVimSearch, FileVimSearchBackward,
};

/// The key context of the command line.
pub const VIM_COMMAND_CONTEXT: &str = "FileVimCommand";

/// What the tab says of a command line that is not a command, as Vim.
pub const NOT_AN_EDITOR_COMMAND: &str = "Not an editor command";

/// Zed's Vim actions that change the text, at once or with the motion that follows: in a deleted
/// file, whose text is read-only, they show the refusal of an edit (L160), as typing does.
const VIM_EDITS: &[&str] = &[
    "vim::AutoIndent",
    "vim::ChangeCase",
    "vim::ChangeToEndOfLine",
    "vim::ConvertToLowerCase",
    "vim::ConvertToUpperCase",
    "vim::Decrement",
    "vim::DeleteLeft",
    "vim::DeleteRight",
    "vim::DeleteToEndOfLine",
    "vim::Exchange",
    "vim::Increment",
    "vim::Indent",
    "vim::InsertEmptyLineAbove",
    "vim::InsertEmptyLineBelow",
    "vim::InsertLineAbove",
    "vim::InsertLineBelow",
    "vim::JoinLines",
    "vim::JoinLinesNoWhitespace",
    "vim::Outdent",
    "vim::Paste",
    "vim::PushAddSurrounds",
    "vim::PushAutoIndent",
    "vim::PushChange",
    "vim::PushChangeSurrounds",
    "vim::PushDelete",
    "vim::PushDeleteSurrounds",
    "vim::PushIndent",
    "vim::PushLowercase",
    "vim::PushOppositeCase",
    "vim::PushOutdent",
    "vim::PushReplace",
    "vim::PushReplaceWithRegister",
    "vim::PushRewrap",
    "vim::PushShellCommand",
    "vim::PushToggleBlockComments",
    "vim::PushToggleComments",
    "vim::PushUppercase",
    "vim::Redo",
    "vim::Repeat",
    "vim::Rewrap",
    "vim::Substitute",
    "vim::SubstituteLine",
    "vim::ToggleBlockComments",
    "vim::ToggleComments",
    "vim::ToggleReplace",
    "vim::Undo",
    "vim::UndoLastLine",
    "vim::UndoReplace",
    "vim::VisualDelete",
    "vim::VisualDeleteLine",
];

/// The Vim state of a tab: the search `/` or `?` opened, the last query, and the command line.
#[derive(Default)]
pub(super) struct FileVim {
    searching: Option<Searching>,
    /// The last query, and whether it searched backward.
    last: Option<(String, bool)>,
    command: Option<Entity<Editor>>,
    /// The command line that was not a command.
    unknown: Option<String>,
    /// The query the last search did not find, as the composer says it.
    not_found: Option<String>,
}

/// A search opened by `/` or `?`: its direction, and where the caret was.
#[derive(Clone, Copy)]
pub(super) struct Searching {
    pub(super) backwards: bool,
    pub(super) origin: Anchor,
}

/// What a command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Nothing, as `:w`: the editor already saved.
    Nothing,
    /// Closes the tab, as `:q`, `:wq` and `:x`.
    Close,
    /// Goes to the line, counted from one.
    Line(u32),
    /// Not a command.
    Unknown,
}

/// What the command line asks for, as Vim reads `:w`, `:q`, `:wq`, `:x`, their long names and
/// their `!`, and a line number.
pub fn command(line: &str) -> Command {
    let line = line.trim().trim_start_matches(':').trim();
    let name = line.strip_suffix('!').unwrap_or(line);
    match name {
        "" | "w" | "write" => Command::Nothing,
        "q" | "quit" | "wq" | "x" | "xit" | "exit" => Command::Close,
        _ => line.parse().map_or(Command::Unknown, Command::Line),
    }
}

/// The match the search goes to from the offset: the first one after it, or the last one before
/// it going backward, around the ends.
pub fn next_match(matches: &[Range<usize>], from: usize, backwards: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let found = if backwards {
        matches.iter().rposition(|found| found.start < from)
    } else {
        matches.iter().position(|found| found.start > from)
    };
    Some(found.unwrap_or(if backwards { matches.len() - 1 } else { 0 }))
}

impl FileTab {
    pub(super) fn with_vim_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &FileVimSearch, window, cx| {
                this.open_vim_search(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FileVimSearchBackward, window, cx| {
                this.open_vim_search(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FileVimNextMatch, window, cx| {
                this.repeat_vim_search(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FileVimPreviousMatch, window, cx| {
                this.repeat_vim_search(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FileVimCommand, window, cx| {
                this.open_vim_command(window, cx);
            }))
    }

    /// Watches the keys typed in the window: a Vim command that edits, in this tab's editor while
    /// its file is deleted, shows the refusal of the edit (L160).
    pub(super) fn observe_vim_edits(cx: &mut Context<Self>) -> gpui::Subscription {
        cx.observe_keystrokes(|tab, event, window, cx| {
            let edits = event
                .action
                .as_ref()
                .is_some_and(|action| VIM_EDITS.contains(&action.name()));
            if edits {
                tab.refuse_vim_edit(window, cx);
            }
        })
    }

    fn refuse_vim_edit(&self, window: &Window, cx: &mut Context<Self>) {
        if self
            .editor()
            .is_some_and(|editor| editor.focus_handle(cx).is_focused(window))
        {
            self.refuse_deleted_edit(cx);
        }
    }

    /// The search `/` or `?` opened, while its field has the focus.
    pub(super) const fn vim_searching(&self) -> Option<Searching> {
        self.vim.searching
    }

    pub(super) const fn end_vim_search(&mut self) {
        self.vim.searching = None;
    }

    /// Whether the command line is open.
    pub const fn vim_command_open(&self) -> bool {
        self.vim.command.is_some()
    }

    pub(super) fn vim_mode_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::vim_mode::enabled(cx) {
            return;
        }
        self.end_vim_search();
        self.clear_vim_message();
        if let Some(field) = self.vim.command.take()
            && field.focus_handle(cx).is_focused(window)
        {
            window.focus(&self.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// `/`, or `?` backward: opens the search bar with an empty query, from the caret.
    pub fn open_vim_search(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor() else {
            return;
        };
        let origin = editor.read(cx).selections.newest_anchor().head();
        self.clear_vim_message();
        self.deploy_search(window, cx);
        self.vim.searching = Some(Searching { backwards, origin });
        self.set_query("", window, cx);
    }

    /// ↩ in the field of `/` or `?`: the caret goes to the match of the query, or of the last one
    /// when nothing was typed, and the keys go back to the file, with the bar open.
    pub(super) fn confirm_vim_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(searching) = self.vim.searching.take() else {
            return;
        };
        let typed = self.query(cx).unwrap_or_default();
        let query = if typed.is_empty() {
            self.vim.last.as_ref().map(|(query, _)| query.clone())
        } else {
            Some(typed.clone())
        };
        if let Some(query) = query
            && let Some(origin) = self.offset(searching.origin, cx)
        {
            if typed.is_empty()
                && let Some(search) = &self.search
            {
                search
                    .field
                    .update(cx, |field, cx| field.set_text(query.clone(), window, cx));
            }
            self.vim_jump(&query, searching.backwards, origin, window, cx);
            self.vim.last = Some((query, searching.backwards));
        }
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// ⎋ in the field of `/` or `?`: the caret goes back to where the search started.
    pub(super) fn cancel_vim_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(searching) = self.vim.searching.take()
            && let Some(origin) = self.offset(searching.origin, cx)
        {
            self.move_caret(origin, window, cx);
        }
    }

    /// `n`, or `N` the other way: the last search again, from the caret.
    fn repeat_vim_search(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((query, backwards)), Some(from)) = (self.vim.last.clone(), self.caret(cx)) else {
            return;
        };
        self.vim_jump(&query, backwards != reverse, from, window, cx);
    }

    /// Puts the caret on the match of the query from the offset; the bar, when it shows the
    /// query, selects the same match.
    fn vim_jump(
        &mut self,
        query: &str,
        backwards: bool,
        from: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Content::Text { buffer, .. } = &self.content else {
            return;
        };
        let matches = find(&buffer.read(cx).text(), query);
        let index = next_match(&matches, from, backwards);
        self.vim.not_found = index.is_none().then(|| query.to_owned());
        let shown = self.query(cx).as_deref() == Some(query);
        if let Some(search) = self.search.as_mut().filter(|_| shown) {
            search.matches = matches;
            search.active = index;
            self.show_matches(window, cx);
        } else if let Some(index) = index {
            self.move_caret(matches[index].start, window, cx);
            cx.notify();
        }
    }

    /// The offset of the caret, once the text is read.
    pub(super) fn caret(&self, cx: &App) -> Option<usize> {
        let editor = self.editor()?.read(cx);
        self.offset(editor.selections.newest_anchor().head(), cx)
    }

    fn offset(&self, anchor: Anchor, cx: &App) -> Option<usize> {
        let editor = self.editor()?.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        Some(anchor.to_offset(&snapshot).0)
    }

    fn move_caret(&self, offset: usize, window: &mut Window, cx: &mut App) {
        if let Some(editor) = self.editor() {
            super::select(editor, offset..offset, window, cx);
        }
    }

    /// `:`: opens the command line, with the focus in it.
    pub fn open_vim_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor().is_none() {
            return;
        }
        self.clear_vim_message();
        let field = cx.new(|cx| Editor::single_line(window, cx));
        window.focus(&field.focus_handle(cx), cx);
        self.vim.command = Some(field);
        cx.notify();
    }

    /// ↩ in the command line: runs it.
    fn run_vim_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.vim.command.take() else {
            return;
        };
        let line = field.read(cx).text(cx);
        window.focus(&self.focus_handle(cx), cx);
        match command(&line) {
            Command::Nothing => {}
            Command::Close => window.dispatch_action(crate::CloseFile.boxed_clone(), cx),
            Command::Line(line) => self.go_to_row(line.saturating_sub(1), window, cx),
            Command::Unknown => self.vim.unknown = Some(line.trim().to_owned()),
        }
        cx.notify();
    }

    /// ⎋ in the command line: closes it.
    fn cancel_vim_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim.command.take().is_some() {
            window.focus(&self.focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Hides what the last command line said, once the person goes on in the file.
    pub(super) fn clear_vim_message(&mut self) {
        self.vim.unknown = None;
        self.vim.not_found = None;
    }

    /// The command line under the file while it is open, or what the last one said.
    pub(super) fn render_vim_command(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(field) = &self.vim.command {
            return Some(
                h_flex()
                    .debug_selector(|| "file-vim-command".to_owned())
                    .key_context(VIM_COMMAND_CONTEXT)
                    .on_action(cx.listener(|this, _: &::menu::Confirm, window, cx| {
                        this.run_vim_command(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &::menu::Cancel, window, cx| {
                        this.cancel_vim_command(window, cx);
                    }))
                    .flex_none()
                    .px_3()
                    .py_1()
                    .gap_1()
                    .border_t_1()
                    .border_color(color(style::BORDER))
                    .child(Label::new(":").size(LabelSize::Small))
                    .child(div().flex_1().child(field.clone()))
                    .into_any_element(),
            );
        }
        if let Some(line) = &self.vim.unknown {
            return Some(vim_message(
                "file-vim-not-a-command",
                format!("{NOT_AN_EDITOR_COMMAND}: {line}"),
            ));
        }
        let query = self.vim.not_found.as_ref()?;
        Some(vim_message(
            "file-vim-search-not-found",
            format!("{PATTERN_NOT_FOUND}: {query}"),
        ))
    }
}

#[cfg(test)]
#[path = "file_tab_vim_tests.rs"]
mod tests;
