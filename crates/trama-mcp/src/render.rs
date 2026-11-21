//! O resultado de uma tool MCP como o modelo o lê (I33): o texto do servidor cercado por crases,
//! cada imagem guardada como arquivo da thread, com o caminho e uma nota, e o `structuredContent`
//! em JSON quando não há `content`.

use std::fmt::Write;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::{
    CallToolResult, ContentBlock, ImageContent, PromptMessage, ResourceContents, Role,
};
use sha2::{Digest, Sha256};

use crate::fence::{fenced, fenced_as};

/// O máximo de imagens num resultado.
pub const MAX_IMAGES: usize = 16;
/// O máximo de bytes somados das imagens de um resultado, depois de decodificadas.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// A nota de um bloco que esta versão do protocolo não conhece.
const LEFT_OUT: &str = "[The result has a content block that was left out.]";

/// O que a chamada de uma tool MCP devolve ao modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoked {
    pub content: String,
    /// Se a chamada falhou ou o servidor disse que deu erro.
    pub is_error: bool,
}

impl Invoked {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
        }
    }
}

/// O resultado como o modelo o lê, com as imagens gravadas em `images`.
pub fn render(result: CallToolResult, images: &Path) -> Invoked {
    let is_error = result.is_error.unwrap_or(false);
    let body = match body(result, images) {
        Ok(body) => body,
        Err(error) => return Invoked::error(error),
    };
    if is_error {
        Invoked::error(format!("MCP server returned an error:\n\n{body}"))
    } else {
        Invoked::ok(body)
    }
}

fn body(result: CallToolResult, images: &Path) -> Result<String, String> {
    let structured = result
        .content
        .is_empty()
        .then_some(result.structured_content)
        .flatten();
    let parts = Parts::of(result.content);
    let mut sections = Vec::new();
    if !parts.texts.is_empty() {
        sections.push(fenced(&parts.texts.join("\n")));
    }
    if let Some(structured) = structured {
        let json = serde_json::to_string_pretty(&structured).unwrap_or_default();
        sections.push(fenced_as("json", &json));
    }
    sections.extend(saved(&parts.pictures, images)?);
    sections.extend(parts.notes);
    if sections.is_empty() {
        return Ok("The MCP tool returned no content.".to_owned());
    }
    Ok(sections.join("\n\n"))
}

/// As mensagens de um prompt como o modelo as lê, na ordem: o texto de cada uma, sem cerca, e a
/// do assistente marcada com `[assistant]`. Cada imagem vira um arquivo em `images`, com o
/// caminho e uma nota.
pub fn prompt_messages(messages: Vec<PromptMessage>, images: &Path) -> Result<String, String> {
    let mut sections = Vec::with_capacity(messages.len());
    for message in messages {
        let parts = Parts::of(vec![message.content]);
        let mut pieces = parts.texts;
        pieces.extend(saved(&parts.pictures, images)?);
        pieces.extend(parts.notes);
        let text = pieces.join("\n\n");
        sections.push(match message.role {
            Role::Assistant => format!("[assistant]\n{text}"),
            Role::User => text,
        });
    }
    Ok(sections.join("\n\n"))
}

/// Os blocos do resultado separados: os textos, as imagens e as notas do que ficou de fora.
#[derive(Default)]
struct Parts {
    texts: Vec<String>,
    pictures: Vec<ImageContent>,
    notes: Vec<String>,
}

impl Parts {
    fn of(content: Vec<ContentBlock>) -> Self {
        let mut parts = Self::default();
        for block in content {
            match block {
                ContentBlock::Text(text) => parts.texts.push(text.text),
                ContentBlock::Image(image) => parts.pictures.push(image),
                ContentBlock::Resource(embedded) => parts.resource(embedded.resource),
                ContentBlock::ResourceLink(link) => parts
                    .notes
                    .push(format!("[The result links the resource `{}`.]", link.uri)),
                ContentBlock::Audio(audio) => parts.notes.push(format!(
                    "[The result has {} audio, which was left out.]",
                    audio.mime_type
                )),
                _ => parts.notes.push(LEFT_OUT.to_owned()),
            }
        }
        parts
    }

    /// Um resource embutido: o texto entra com os outros, e o binário vira uma nota.
    fn resource(&mut self, resource: ResourceContents) {
        match resource {
            ResourceContents::TextResourceContents { text, .. } => self.texts.push(text),
            ResourceContents::BlobResourceContents { uri, .. } => self.notes.push(format!(
                "[The result has the binary resource `{uri}`, which was left out.]"
            )),
            _ => self.notes.push(LEFT_OUT.to_owned()),
        }
    }
}

/// Grava as imagens e devolve, para cada uma, o link e a nota que o modelo lê.
fn saved(pictures: &[ImageContent], images: &Path) -> Result<Vec<String>, String> {
    if pictures.len() > MAX_IMAGES {
        return Err(format!(
            "MCP result contains more than {MAX_IMAGES} images, so none was kept."
        ));
    }
    let mut decoded = Vec::with_capacity(pictures.len());
    let mut total = 0;
    for picture in pictures {
        let bytes = STANDARD
            .decode(picture.data.trim())
            .map_err(|_| "MCP image block is not valid base64.".to_owned())?;
        total += bytes.len();
        if total > MAX_IMAGE_BYTES {
            return Err(format!(
                "MCP result images add up to more than {} MiB, so none was kept.",
                MAX_IMAGE_BYTES / (1024 * 1024)
            ));
        }
        decoded.push((picture.mime_type.as_str(), bytes));
    }
    decoded
        .into_iter()
        .map(|(mime, bytes)| {
            let path = write(images, mime, &bytes, "img")
                .map_err(|error| format!("MCP image was not saved: {error}."))?;
            Ok(format!(
                "![MCP image]({path})\n[The MCP server returned an image ({mime}, {} bytes). It \
                 was saved as a file of this thread at `{path}`; you cannot see it, but you can \
                 pass the path to a tool or show it to the person.]",
                bytes.len(),
                path = path.display()
            ))
        })
        .collect()
}

/// Grava o arquivo em `dir` com um nome tirado do conteúdo, para o mesmo arquivo não repetir, e
/// a extensão do tipo MIME, ou `fallback` quando o tipo não dá uma.
pub fn write(dir: &Path, mime: &str, bytes: &[u8], fallback: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let digest = Sha256::digest(bytes);
    let name = digest.iter().take(8).fold(String::new(), |mut name, byte| {
        let _ = write!(name, "{byte:02x}");
        name
    });
    let path = dir.join(format!("mcp-{name}.{}", extension(mime, fallback)));
    if !path.exists() {
        fs::write(&path, bytes)?;
    }
    Ok(path)
}

/// A extensão do arquivo com este tipo MIME, ou `fallback`.
fn extension(mime: &str, fallback: &str) -> String {
    let subtype = mime
        .split_once('/')
        .map_or("", |(_, subtype)| subtype)
        .split(['+', ';'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match subtype.as_str() {
        "jpeg" => "jpg".to_owned(),
        "" => fallback.to_owned(),
        other
            if other
                .chars()
                .all(|character| character.is_ascii_alphanumeric()) =>
        {
            other.to_owned()
        }
        _ => fallback.to_owned(),
    }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
