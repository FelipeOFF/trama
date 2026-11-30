//! The images of the draft and the transcript (L40): the ones the view has, the ones it reads
//! from the thread's assets, the ones it saves before the draft can be sent, and whether each one
//! is folded under its "image ⌄" label.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use editor::actions::Paste;
use editor::display_map::BlockContext;
use gpui::{ClipboardEntry, ElementId, Image, ImageFormat, WeakEntity, img};
use ui::prelude::*;

use super::block_render::flatten;
use super::{DraftSend, ThreadView};
use crate::composer;
use crate::composer_settings::ImageDisplay;

/// Width of an image at the column's width, in the draft and the transcript.
const IMAGE_WIDTH: f32 = 560.0;
/// Rows below the "image ⌄" label taken by the expanded image (at the 21 px prose line).
pub(super) const IMAGE_ROWS: u8 = 18;
/// Rows below the label taken by a thumbnail, and its widest.
pub(super) const THUMBNAIL_ROWS: u8 = 6;
const THUMBNAIL_WIDTH: f32 = 180.0;

/// What the thread says when the person pastes an image of a type the models do not read.
pub const UNSUPPORTED_IMAGE: &str = "Only PNG, JPEG, GIF and WebP images can be sent to the agent.";

/// The view's images, by the source of their line.
pub(super) struct ImageState {
    /// The images of the draft and the transcript.
    images: HashMap<String, Arc<Image>>,
    /// The images of the thread being read from their assets.
    loading: HashSet<String>,
    /// The pasted or dropped images still being saved as assets.
    pending_saves: usize,
    /// The send the person asked for while an image was being saved.
    send_after_save: Option<DraftSend>,
    /// The images the person folded or unfolded, by source and occurrence; the others follow
    /// `display`.
    folded: HashMap<String, HashMap<usize, bool>>,
    display: ImageDisplay,
}

impl ImageState {
    pub(super) fn new(display: ImageDisplay) -> Self {
        Self {
            images: HashMap::new(),
            loading: HashSet::new(),
            pending_saves: 0,
            send_after_save: None,
            folded: HashMap::new(),
            display,
        }
    }

    /// The image of the source, once the view has it.
    pub(super) fn get(&self, source: &str) -> Option<Arc<Image>> {
        self.images.get(source).cloned()
    }

    pub(super) fn contains(&self, source: &str) -> bool {
        self.images.contains_key(source)
    }

    pub(super) fn insert(&mut self, source: String, image: Arc<Image>) {
        self.images.insert(source, image);
    }

    /// Whether `thread_layout.image_display` shows thumbnails.
    pub(super) fn thumbnails(&self) -> bool {
        self.display == ImageDisplay::Thumbnail
    }

    /// Whether the occurrence of the source is folded: as the person left it, or as the setting
    /// says.
    pub(super) fn folded(&self, source: &str, occurrence: usize) -> bool {
        self.folded
            .get(source)
            .and_then(|folded| folded.get(&occurrence))
            .copied()
            .unwrap_or(self.display == ImageDisplay::Collapsed)
    }

    /// Folds the occurrence of the source if it is unfolded, and unfolds it if it is folded.
    pub(super) fn toggle(&mut self, source: &str, occurrence: usize) {
        let folded = !self.folded(source, occurrence);
        self.folded
            .entry(source.to_owned())
            .or_default()
            .insert(occurrence, folded);
    }

    /// Marks the source as being read, when the view neither has it nor reads it already.
    pub(super) fn start_loading(&mut self, source: &str) -> bool {
        !self.images.contains_key(source) && self.loading.insert(source.to_owned())
    }

    /// Whether an image is still being saved, so the draft waits before it is sent.
    pub(super) const fn saving(&self) -> bool {
        self.pending_saves > 0
    }

    pub(super) const fn start_save(&mut self) {
        self.pending_saves += 1;
    }

    pub(super) const fn finish_save(&mut self) {
        self.pending_saves -= 1;
    }

    /// Keeps the send for when the images finish saving.
    pub(super) const fn send_after_saves(&mut self, send: DraftSend) {
        self.send_after_save = Some(send);
    }

    /// Forgets the send that waited, as when an image could not be saved.
    pub(super) const fn drop_waiting_send(&mut self) {
        self.send_after_save = None;
    }

    /// The send that waited, once the last image is saved.
    pub(super) const fn take_waiting_send(&mut self) -> Option<DraftSend> {
        if self.pending_saves == 0 {
            self.send_after_save.take()
        } else {
            None
        }
    }
}

impl ThreadView {
    /// Gives the image a name the draft's markdown can show, as `![image](name)`.
    pub fn add_image(&mut self, name: &str, image: Arc<Image>) {
        self.images.insert(name.to_owned(), image);
    }

    /// Whether the image of the line with the source is folded under its "image ⌄" label: as
    /// the person left it, or as `thread_layout.image_display` says.
    pub fn image_folded(&self, source: &str) -> bool {
        self.images.folded(source, 0)
    }

    /// Folds or unfolds the image of the line with the source under its "image ⌄" label.
    pub fn toggle_image(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_image_occurrence(source, 0, window, cx);
    }

    fn toggle_image_occurrence(
        &mut self,
        source: &str,
        occurrence: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.images.toggle(source, occurrence);
        self.rendered.invalidate();
        self.render_markdown(window, cx);
        cx.notify();
    }

    /// Pastes into the draft (L40): an image becomes an asset of the thread with its line, and a
    /// text from the size of `composer.paste_attachment_chars` becomes an attachment. Anything
    /// else, or a paste outside the draft, goes on to the editor.
    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.caret_in_draft(cx).is_none() {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let mut images = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    images.push((image.bytes.clone(), image.format));
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    images.extend(paths.paths().iter().filter_map(|path| image_file(path)));
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if !images.is_empty() {
            cx.stop_propagation();
            for (bytes, format) in images {
                self.attach_image(bytes, format, window, cx);
            }
            return;
        }
        let pasted = item
            .text()
            .and_then(|text| composer::pasted(&text, self.paste_attachment_chars));
        if let Some(attachment) = pasted {
            cx.stop_propagation();
            let line = self.store.update(cx, |store, _| {
                let id = store.add_attachment(attachment.clone());
                composer::attachment_line(&id, &attachment)
            });
            self.insert_line(&line, window, cx);
        }
    }

    /// Takes the image files dropped on the thread into the draft, as a paste of them.
    pub fn drop_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        for (bytes, format) in paths.iter().filter_map(|path| image_file(path)) {
            self.attach_image(bytes, format, window, cx);
        }
    }

    /// Keeps the image as an asset of the thread, then puts its line in the draft.
    fn attach_image(
        &mut self,
        bytes: Vec<u8>,
        format: ImageFormat,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(media_type) = composer::media_type(&format!("image.{}", format.extension()))
        else {
            self.store
                .update(cx, |store, cx| store.report(UNSUPPORTED_IMAGE, cx));
            return;
        };
        self.images.start_save();
        let image = Arc::new(Image::from_bytes(format, bytes.clone()));
        let saved = self.store.read(cx).save_image(bytes, media_type);
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            this.update_in(cx, |this, window, cx| {
                this.images.finish_save();
                match flatten(saved) {
                    Ok(block) => {
                        let line = composer::image_line(&block.asset);
                        this.images.insert(asset_source(&block.asset), image);
                        this.insert_line(&line, window, cx);
                    }
                    Err(error) => {
                        this.images.drop_waiting_send();
                        this.store.update(cx, |store, cx| store.report(&error, cx));
                    }
                }
                if let Some(send) = this.images.take_waiting_send() {
                    this.submit_draft(send, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the thread's images that the document shows and the view does not have yet.
    pub(super) fn load_images(
        &mut self,
        sources: Vec<String>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        for source in sources {
            let Some(asset) = source.strip_prefix(composer::ASSET_SCHEME) else {
                continue;
            };
            if !self.images.start_loading(&source) {
                continue;
            }
            let format = composer::media_type(asset).and_then(ImageFormat::from_mime_type);
            let read = self.store.read(cx).read_image(asset.to_owned());
            cx.spawn_in(window, async move |this, cx| {
                let read = flatten(read.await);
                this.update_in(cx, |this, window, cx| match (read, format) {
                    (Ok(bytes), Some(format)) => {
                        this.images
                            .insert(source, Arc::new(Image::from_bytes(format, bytes)));
                        this.rendered.invalidate();
                        this.render_markdown(window, cx);
                        cx.notify();
                    }
                    (Err(error), _) => {
                        tracing::warn!(%error, "an image of the thread could not be read");
                    }
                    (Ok(_), None) => {}
                })
                .ok();
            })
            .detach();
        }
    }
}

/// The source of an image line, `![image](source)`.
pub(super) fn image_source(line: &str) -> &str {
    line.rsplit_once("](")
        .map_or("", |(_, source)| source.trim_end_matches(')'))
}

/// An image line as the view shows it.
pub(super) struct ShownImage {
    pub(super) image: Option<Arc<Image>>,
    pub(super) folded: bool,
    /// The rows below the label the image takes: the thumbnail's or the full image's.
    pub(super) rows: u8,
    pub(super) source: SharedString,
    pub(super) occurrence: usize,
}

pub(super) fn render_image(
    shown: &ShownImage,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let view = view.clone();
    let source = shown.source.clone();
    let occurrence = shown.occurrence;
    let thumbnail = shown.rows == THUMBNAIL_ROWS;
    v_flex()
        .pl(cx.margins.gutter.full_width())
        .child(
            h_flex()
                .id(ElementId::Name(
                    format!("image-toggle-{source}-{occurrence}").into(),
                ))
                .debug_selector(move || {
                    if occurrence == 0 {
                        "image-toggle".to_owned()
                    } else {
                        format!("image-toggle-{}", occurrence + 1)
                    }
                })
                .gap_1()
                .cursor_pointer()
                .child(Label::new("image").color(Color::Muted))
                .child(
                    Icon::new(if shown.folded {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
                )
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.toggle_image_occurrence(&source, occurrence, window, cx);
                    })
                    .ok();
                }),
        )
        .when_some(
            shown.image.clone().filter(|_| shown.rows > 0),
            |this, image| {
                let height = f32::from(cx.line_height).mul_add(f32::from(shown.rows), -8.0);
                let width = if thumbnail {
                    THUMBNAIL_WIDTH
                } else {
                    IMAGE_WIDTH
                };
                this.child(
                    img(image)
                        .debug_selector(move || {
                            let name = if thumbnail {
                                "image-thumbnail"
                            } else {
                                "pasted-image"
                            };
                            if occurrence == 0 {
                                name.to_owned()
                            } else {
                                format!("{name}-{}", occurrence + 1)
                            }
                        })
                        .mt_2()
                        .max_w(px(width))
                        .h(px(height))
                        .rounded_md(),
                )
            },
        )
        .into_any_element()
}

/// The source of the line of an asset of the thread.
fn asset_source(asset: &str) -> String {
    format!("{}{asset}", composer::ASSET_SCHEME)
}

/// The bytes and format of a file that is an image the models read, from its extension.
fn image_file(path: &Path) -> Option<(Vec<u8>, ImageFormat)> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let format = composer::media_type(&name).and_then(ImageFormat::from_mime_type)?;
    match std::fs::read(path) {
        Ok(bytes) => Some((bytes, format)),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "a dropped image could not be read");
            None
        }
    }
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
