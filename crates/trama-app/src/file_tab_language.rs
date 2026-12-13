//! The language of a file the app does not know yet (#225): the tab shows the text plain at once,
//! has the recommended extension installed in the background, as the reference, and highlights
//! the file when it arrives. When the installation fails, as offline, the text stays plain with a
//! warning, and the next opening of a file of the language tries again.

use gpui::{App, Context, IntoElement, Task, Window, div};
use language::LanguageAwareStyling;
use ui::{Label, LabelSize, prelude::*};

use super::{Content, FileTab};

/// The warning of a failed installation, as the reference's, before the error.
pub const LANGUAGE_INSTALL_FAILED: &str = "Couldn't install the recommended extension: ";

/// The tab's installation of its file's language, and how the last one ended.
#[derive(Default)]
pub(super) struct LanguageInstall {
    task: Option<Task<()>>,
    error: Option<SharedString>,
}

impl FileTab {
    /// Installs the recommended extension when the tab shows text without a language.
    pub(super) fn install_language(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Content::Text { buffer, .. } = &self.content else {
            return;
        };
        if buffer.read(cx).language().is_some() {
            return;
        }
        let Some(install) = crate::languages::install_for(&self.file.path, cx) else {
            return;
        };
        self.language_install.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = install.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        this.language_install.error = None;
                        this.refresh_language(window, cx);
                    }
                    Err(error) => {
                        this.language_install.error =
                            Some(format!("{LANGUAGE_INSTALL_FAILED}{error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The pieces of the text the syntax colors, in order; none without a language.
    pub fn highlighted(&self, cx: &App) -> Vec<String> {
        let Content::Text { buffer, .. } = &self.content else {
            return Vec::new();
        };
        let snapshot = buffer.read(cx).snapshot();
        let styling = LanguageAwareStyling {
            tree_sitter: true,
            diagnostics: false,
        };
        snapshot
            .chunks(0..snapshot.len(), styling)
            .filter(|chunk| chunk.syntax_highlight_id.is_some())
            .map(|chunk| chunk.text.to_owned())
            .collect()
    }

    /// The warning of the failed installation, if the last one failed.
    pub fn language_install_error(&self) -> Option<&str> {
        self.language_install.error.as_deref()
    }

    pub(super) fn render_language_error(&self) -> Option<impl IntoElement> {
        self.language_install.error.clone().map(|error| {
            div()
                .px_2()
                .py_1()
                .debug_selector(|| "file-language-error".to_owned())
                .child(
                    Label::new(error)
                        .size(LabelSize::Small)
                        .color(Color::Warning),
                )
        })
    }
}
