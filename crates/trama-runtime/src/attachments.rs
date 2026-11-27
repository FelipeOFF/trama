//! The texts attached to the thread's messages (L46), such as a large paste: kept in
//! `attachments/<id>/<name>` inside the thread's files ([`crate::Instance::thread_files`]), which
//! a deleted thread takes along and a fork copies. The model gets the attachment's
//! `attachment://<id>/<name>` URI and reads it on demand with `read_file`, as in the reference.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use trama_core::redaction::Redactions;
use trama_core::{ATTACHMENT_SCHEME, Attachment, ContentBlock, ThreadId};

use crate::Instance;

/// The folder of the attachments inside the thread's files.
const ATTACHMENTS: &str = "attachments";

/// The name an attachment is kept under when the one it came with is not a plain file name.
const FALLBACK_NAME: &str = "attachment.txt";

/// The folder of the thread's attachments.
pub fn folder(instance: &Instance, thread: ThreadId) -> PathBuf {
    instance.thread_files(thread).join(ATTACHMENTS)
}

/// Whether the text is a plain file name: no path, no leading dot.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Keeps each attachment of the message that is not kept yet among the thread's files, and gives
/// it the id its URI carries. The id comes from the text, so the same text is kept once. An
/// attachment that could not be written keeps no id, and the model reads its text in full.
pub fn keep(
    instance: &Instance,
    thread: ThreadId,
    content: &mut [ContentBlock],
    redactions: &Redactions,
) {
    for block in content {
        let ContentBlock::Attachment(attachment) = block else {
            continue;
        };
        if !attachment.id.is_empty() {
            continue;
        }
        attachment.text = redactions.text(&attachment.text).into_owned();
        attachment.name = redactions.text(&attachment.name).into_owned();
        if !plain(&attachment.name) {
            FALLBACK_NAME.clone_into(&mut attachment.name);
        }
        let id = id_of(attachment);
        let path = folder(instance, thread).join(&id).join(&attachment.name);
        match write(&path, attachment.text.as_bytes()) {
            Ok(()) => attachment.id = id,
            Err(error) => {
                tracing::warn!(%thread, %error, "an attachment went to the model in full");
            }
        }
    }
}

fn id_of(attachment: &Attachment) -> String {
    let digest = Sha256::digest(attachment.text.as_bytes());
    let mut id = String::new();
    for byte in digest.iter().take(16) {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Writes the attachment through a temporary file, so a reader never sees half of it. A kept
/// attachment does not change.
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

/// The path inside the attachments folder that the URI names, `<id>/<name>`; `None` when the
/// text is not an attachment URI.
pub fn located(uri: &str) -> Option<Result<String, String>> {
    let rest = uri.strip_prefix(ATTACHMENT_SCHEME)?;
    let found = rest.split_once('/').filter(|(id, name)| {
        !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()) && plain(name)
    });
    Some(found.map(|(id, name)| format!("{id}/{name}")).ok_or_else(|| {
        format!(
            "`{uri}` is not an attachment URI; use the exact {ATTACHMENT_SCHEME} reference from \
             the conversation."
        )
    }))
}

/// Copies the thread's attachments before the fork is published.
pub fn copy(instance: &Instance, from: ThreadId, to: ThreadId) -> io::Result<()> {
    copy_tree(&folder(instance, from), &folder(instance, to))
}

fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(source) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    fs::create_dir_all(target)?;
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let to = target.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}
