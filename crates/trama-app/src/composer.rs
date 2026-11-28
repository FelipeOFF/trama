//! What the composer sends (L40).
//!
//! The draft is markdown, where an image the person pasted or dropped is a line of its own,
//! `![image](asset://<asset>)`, and a pasted text kept as an attachment is a line
//! `[pasted-text.txt · N lines](attachment://<id>)`. Sending reads those
//! lines back into the message's image and attachment blocks, and the transcript shows the
//! recorded blocks as the same lines.

use std::collections::HashMap;

use trama_core::{Attachment, ContentBlock, ImageBlock, MessageId};
use trama_runtime::{CheckoutMode, ModelSpec};

/// The source of an image line that names an asset of the thread.
pub const ASSET_SCHEME: &str = "asset://";
/// The source of an attachment line.
pub const ATTACHMENT_SCHEME: &str = "attachment://";
/// The name of a pasted text kept as an attachment, as in the reference.
pub const PASTED_TEXT_NAME: &str = "pasted-text.txt";

#[derive(Debug)]
pub(crate) struct Draft {
    pub text: String,
    pub attachments: HashMap<String, Attachment>,
    pub model: Option<ModelSpec>,
    pub checkout: Option<CheckoutMode>,
}

impl Draft {
    pub const fn is_empty(&self) -> bool {
        self.text.is_empty() && self.model.is_none() && self.checkout.is_none()
    }
}

pub(crate) fn recorded_attachment_id(message: MessageId, index: usize) -> String {
    format!("{message}-{index}")
}

/// The line of an image of the thread.
pub fn image_line(asset: &str) -> String {
    format!("![image]({ASSET_SCHEME}{asset})")
}

/// The line of an attachment, under the id the draft knows it by.
pub fn attachment_line(id: &str, attachment: &Attachment) -> String {
    let lines = attachment.text.lines().count();
    let unit = if lines == 1 { "line" } else { "lines" };
    format!(
        "[{} · {lines} {unit}]({ATTACHMENT_SCHEME}{id})",
        attachment.name
    )
}

/// The text kept as an attachment when it reaches the size from which a paste becomes one.
pub fn pasted(text: &str, attachment_chars: usize) -> Option<Attachment> {
    (text.chars().count() >= attachment_chars).then(|| Attachment::new(PASTED_TEXT_NAME, text))
}

/// The blocks of the message the draft sends: its text, with each image line as the image and
/// each attachment line the draft knows as the attachment.
pub fn blocks(draft: &str, attachments: &HashMap<String, Attachment>) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let flush = |text: &mut Vec<&str>, blocks: &mut Vec<ContentBlock>| {
        let joined = text.join("\n");
        let joined = joined.trim();
        if !joined.is_empty() {
            blocks.push(ContentBlock::Text {
                text: joined.to_owned(),
            });
        }
        text.clear();
    };
    for line in draft.lines() {
        let block = image(line)
            .map(ContentBlock::Image)
            .or_else(|| attachment(line, attachments).map(ContentBlock::Attachment));
        match block {
            Some(block) => {
                flush(&mut text, &mut blocks);
                blocks.push(block);
            }
            None => text.push(line),
        }
    }
    flush(&mut text, &mut blocks);
    blocks
}

/// The image of a line that holds only an image of the thread.
fn image(line: &str) -> Option<ImageBlock> {
    let asset = line
        .trim()
        .strip_prefix("![")?
        .strip_suffix(')')?
        .split_once("](")?
        .1
        .strip_prefix(ASSET_SCHEME)?;
    let media_type = media_type(asset)?;
    Some(ImageBlock {
        asset: asset.to_owned(),
        media_type: media_type.to_owned(),
        data: None,
    })
}

fn attachment(line: &str, attachments: &HashMap<String, Attachment>) -> Option<Attachment> {
    attachments.get(attachment_id(line)?).cloned()
}

pub(crate) fn attachment_id(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix('[')?
        .strip_suffix(')')?
        .split_once("](")?
        .1
        .strip_prefix(ATTACHMENT_SCHEME)
}

/// The media type of an asset, from its extension: the types the runtime keeps.
pub fn media_type(asset: &str) -> Option<&'static str> {
    let (_, extension) = asset.rsplit_once('.')?;
    Some(match extension {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}
