//! The thread's assets (L40): the images the person sends, kept in `assets/` inside the thread's
//! files ([`crate::Instance::thread_files`]), which a deleted thread takes along and a fork copies.
//!
//! A message holds only the asset's name; the bytes are read for each request to the model, and
//! only for a model that reads images.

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

/// The folder of the thread's assets.
fn folder(instance: &Instance, thread: ThreadId) -> PathBuf {
    instance.thread_files(thread).join(ASSETS)
}

/// The file of the asset, if the name is one the runtime gives: a plain file name, with no path.
fn file(instance: &Instance, thread: ThreadId, asset: &str) -> Result<PathBuf, RuntimeError> {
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
        let Some(&(media_type, extension)) =
            IMAGE_TYPES.iter().find(|(known, _)| *known == media_type)
        else {
            return Err(asset_error(
                thread,
                "",
                format!("{media_type} is not an image type the models read"),
            ));
        };
        self.inner.db.run(move |db| db.thread(thread)).await?;
        let digest = Sha256::digest(&bytes);
        let mut asset = String::new();
        for byte in digest.iter().take(16) {
            let _ = write!(asset, "{byte:02x}");
        }
        let _ = write!(asset, ".{extension}");
        let path = file(&self.inner.instance, thread, &asset)?;
        let written = tokio::task::spawn_blocking(move || write(&path, &bytes))
            .await
            .map_err(io::Error::other)
            .and_then(|written| written);
        written.map_err(|error| asset_error(thread, &asset, error.to_string()))?;
        Ok(ImageBlock {
            asset,
            media_type: media_type.to_owned(),
            data: None,
        })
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

/// Writes the asset through a temporary file, so a reader never sees half of it.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    io::Write::write_all(&mut temporary, bytes)?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Fills in the bytes of the images of the messages, for the request to the model. For a model
/// that does not read images, the images stay without bytes, so they go as a note, and the count
/// of them comes back. An image whose asset cannot be read goes as [`IMAGE_UNREADABLE`].
pub fn fill(instance: &Instance, thread: ThreadId, messages: &mut [Message], reads: bool) -> usize {
    let mut withheld = 0;
    for block in messages.iter_mut().flat_map(|message| &mut message.content) {
        let ContentBlock::Image(image) = block else {
            continue;
        };
        if !reads {
            withheld += 1;
            continue;
        }
        let read = file(instance, thread, &image.asset).and_then(|path| {
            fs::read(path).map_err(|error| asset_error(thread, &image.asset, error.to_string()))
        });
        match read {
            Ok(bytes) => {
                image.data = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
            }
            Err(error) => {
                tracing::warn!(%error, "an image of the thread went as a note");
                *block = ContentBlock::Text {
                    text: IMAGE_UNREADABLE.to_owned(),
                };
            }
        }
    }
    withheld
}

/// The images of the turn's messages, as the person sent them.
pub fn count(messages: &[Message]) -> usize {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .filter(|block| matches!(block, ContentBlock::Image(_)))
        .count()
}

/// Copies the assets of the thread to its fork, whose transcript names them. Nothing to copy is
/// not a problem; a copy that fails leaves the fork with notes in place of the images.
pub fn copy(instance: &Instance, from: ThreadId, to: ThreadId) {
    let (source, target) = (folder(instance, from), folder(instance, to));
    let Ok(entries) = fs::read_dir(&source) else {
        return;
    };
    let copied = fs::create_dir_all(&target).and_then(|()| {
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                fs::copy(entry.path(), target.join(entry.file_name()))?;
            }
        }
        Ok(())
    });
    if let Err(error) = copied {
        tracing::warn!(%error, %from, %to, "the fork did not get the images of its thread");
    }
}
