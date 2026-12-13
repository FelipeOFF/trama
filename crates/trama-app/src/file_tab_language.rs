//! The language of a file the app does not know yet (#225): the tab shows the text plain at once,
//! has the recommended extension installed in the background, as the reference, and highlights
//! the file when it arrives. When the installation fails, as offline, the text stays plain with a
//! warning, and the next opening of a file of the language tries again.

use std::path::Path;
use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{App, Context, EntityId, IntoElement, Task, Window, div};
use language::Language;
use language::LanguageAwareStyling;
use ui::{Label, LabelSize, prelude::*};

use super::{Content, FileTab};

/// The warning of a failed installation, as the reference's, before the error.
pub const LANGUAGE_INSTALL_FAILED: &str = "Couldn't install the recommended extension: ";

/// The tab's installation of its file's language, and how the last one ended.
#[derive(Default)]
pub(super) struct LanguageInstall {
    task: Option<Task<()>>,
    watch: Option<Task<()>>,
    error: Option<SharedString>,
}

impl FileTab {
    /// Installs the recommended extension when the tab shows text without a language.
    pub(super) fn install_language(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.language_install = LanguageInstall::default();
        let Content::Text { buffer, .. } = &self.content else {
            return;
        };
        if buffer.read(cx).language().is_some() {
            return;
        }
        let buffer = buffer.entity_id();
        let path = self.file.path.clone();
        let registry = crate::languages::registry(cx);
        let mut changes = registry.subscribe();
        self.language_install.watch = Some(cx.spawn_in(window, {
            let registry = Arc::clone(&registry);
            let path = path.clone();
            async move |this, cx| {
                // A different tab may already have registered the language during the file read.
                while changes.next().await.is_some() {
                    if let Some(language) = crate::languages::for_path(&registry, &path).await {
                        this.update_in(cx, |this, window, cx| {
                            if this.shows_buffer(&path, buffer) {
                                this.apply_file_language(Some(language), window, cx);
                            }
                        })
                        .ok();
                        break;
                    }
                }
            }
        }));
        let Some(install) = crate::languages::install_for(&path, cx) else {
            return;
        };
        self.language_install.task = Some(cx.spawn_in(window, async move |this, cx| {
            let error = match install.await {
                Ok(()) if crate::languages::for_path(&registry, &path).await.is_some() => return,
                Ok(()) => "the extension provides no language for this file".into(),
                Err(error) => error,
            };
            this.update_in(cx, |this, _, cx| {
                if this.shows_buffer(&path, buffer) && this.language_name(cx).is_none() {
                    this.language_install.error =
                        Some(format!("{LANGUAGE_INSTALL_FAILED}{error}").into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn shows_buffer(&self, path: &Path, id: EntityId) -> bool {
        self.file.path == path
            && matches!(&self.content, Content::Text { buffer, .. } if buffer.entity_id() == id)
    }

    pub(super) fn apply_file_language(
        &mut self,
        language: Option<Arc<Language>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Content::Text {
            buffer, markdown, ..
        } = &mut self.content
        else {
            return;
        };
        *markdown = language
            .as_ref()
            .is_some_and(|lang| lang.name().as_ref() == "Markdown");
        if language.is_some() {
            self.language_install.error = None;
        }
        buffer.update(cx, |buffer, cx| buffer.set_language(language, cx));
        self.restyle(window, cx);
        cx.notify();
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
