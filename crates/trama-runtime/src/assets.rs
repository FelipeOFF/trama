//! The thread's assets (L40): the images the person sends, kept in `assets/` inside the thread's
//! files ([`crate::Instance::thread_files`]), which a deleted thread takes along and a fork copies.
//!
//! A message holds only the asset's name; the bytes are read for each request to the model, and
//! only for a model that reads images.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest, Sha256};
use trama_core::{ContentBlock, ImageBlock, Message, ThreadId};

use crate::{Instance, Runtime, RuntimeError};

/// The folder of the assets inside the thread's files.
const ASSETS: &str = "assets";

/// What the model reads in place of an image whose asset could not be read.
pub const IMAGE_UNREADABLE: &str =
    "[An image was attached here, but its file could not be read, so it was not sent.]";

/// The image types the four APIs take, with the extension of their asset.
const IMAGE_TYPES: [(&str, &str); 4] = [
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
];

/// The block of an image of a type the models read, with the name of its asset: the image's
/// bytes name it, so the same image is kept once.
pub fn image_block(bytes: &[u8], media_type: &str) -> Option<ImageBlock> {
    let &(media_type, extension) = IMAGE_TYPES.iter().find(|(known, _)| *known == media_type)?;
    let digest = Sha256::digest(bytes);
    let mut asset = String::new();
    for byte in digest.iter().take(16) {
        let _ = write!(asset, "{byte:02x}");
    }
    let _ = write!(asset, ".{extension}");
    Some(ImageBlock {
        asset,
        media_type: media_type.to_owned(),
        data: None,
    })
}

/// The type of the image by the signature at the start of its bytes, among the types the models
/// read.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// The folder of the thread's assets.
fn folder(instance: &Instance, thread: ThreadId) -> PathBuf {
    instance.thread_files(thread).join(ASSETS)
}

/// The file of the asset, if the name is one the runtime gives: a plain file name, with no path.
pub fn file(instance: &Instance, thread: ThreadId, asset: &str) -> Result<PathBuf, RuntimeError> {
    let plain = !asset.is_empty()
        && !asset.starts_with('.')
        && asset
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !plain {
        return Err(asset_error(thread, asset, "the name is not an asset's"));
    }
    Ok(folder(instance, thread).join(asset))
}

fn asset_error(thread: ThreadId, asset: &str, reason: impl Into<String>) -> RuntimeError {
    RuntimeError::Asset {
        thread,
        asset: asset.to_owned(),
        reason: reason.into(),
    }
}

impl Runtime {
    /// Keeps the image as an asset of the thread and gives the block a message sends it in. The
    /// asset is named after its bytes, so the same image is kept once.
    ///
    /// Only PNG, JPEG, GIF and WebP are taken, the types the model APIs read.
    pub async fn save_image(
        &self,
        thread: ThreadId,
        bytes: Vec<u8>,
        media_type: &str,
    ) -> Result<ImageBlock, RuntimeError> {
        let Some(block) = image_block(&bytes, media_type) else {
            return Err(asset_error(
                thread,
                "",
                format!("{media_type} is not an image type the models read"),
            ));
        };
        self.inner.db.run(move |db| db.thread(thread)).await?;
        let asset = block.asset.clone();
        let path = file(&self.inner.instance, thread, &asset)?;
        let written = tokio::task::spawn_blocking(move || write_once(&path, &bytes))
            .await
            .map_err(io::Error::other)
            .and_then(|written| written);
        written.map_err(|error| asset_error(thread, &asset, error.to_string()))?;
        Ok(block)
    }

    /// The bytes of the thread's image asset.
    pub async fn image(&self, thread: ThreadId, asset: &str) -> Result<Vec<u8>, RuntimeError> {
        let path = file(&self.inner.instance, thread, asset)?;
        tokio::task::spawn_blocking(move || fs::read(path))
            .await
            .map_err(io::Error::other)
            .and_then(|read| read)
            .map_err(|error| asset_error(thread, asset, error.to_string()))
    }
}

/// Writes the file through a temporary file in its folder, so a reader never sees half of it. A
/// file that exists stays as it is: an asset or an attachment does not change once kept.
pub fn write_once(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.is_file() {
        return Ok(());
    }
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    io::Write::write_all(&mut temporary, bytes)?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists && path.is_file() => {
            Ok(())
        }
        Err(error) => Err(error.error),
    }
}

/// Fills in the image bytes for a model that reads images. An unreadable asset goes as a note.
pub fn fill(instance: &Instance, thread: ThreadId, messages: &mut [Message]) {
    let mut encoded = HashMap::new();
    for block in messages.iter_mut().flat_map(|message| &mut message.content) {
        let ContentBlock::Image(image) = block else {
            continue;
        };
        let data = encoded.entry(image.asset.clone()).or_insert_with(|| {
            file(instance, thread, &image.asset)
                .and_then(|path| {
                    fs::read(path)
                        .map_err(|error| asset_error(thread, &image.asset, error.to_string()))
                })
                .inspect_err(
                    |error| tracing::warn!(%error, "an image of the thread went as a note"),
                )
                .ok()
                .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
        });
        if data.is_some() {
            image.data.clone_from(data);
        } else {
            *block = ContentBlock::Text {
                text: IMAGE_UNREADABLE.to_owned(),
            };
        }
    }
}

/// The images of the turn's messages, as the person sent them.
pub fn count<'a>(messages: impl Iterator<Item = &'a Message>) -> usize {
    messages
        .flat_map(|message| &message.content)
        .filter(|block| matches!(block, ContentBlock::Image(_)))
        .count()
}

/// Copies the thread's assets, and the texts attached to its messages (L46), before the fork is
/// published.
pub fn copy(instance: &Instance, from: ThreadId, to: ThreadId) -> io::Result<()> {
    crate::attachments::copy(instance, from, to)?;
    let (source, target) = (folder(instance, from), folder(instance, to));
    let entries = match fs::read_dir(&source) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    fs::create_dir_all(&target)?;
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            fs::copy(entry.path(), target.join(entry.file_name()))?;
        }
    }
    Ok(())
}
