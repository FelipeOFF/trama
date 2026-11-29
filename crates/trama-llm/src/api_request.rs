//! A projeção do transcript para APIs de modelo, antes da serialização de cada adapter.

use serde_json::Value;
use trama_core::{ContentBlock, ImageBlock, NativeCompaction, Reasoning, Role, ThreadId};

use crate::{Intent, PromptCache, Request, Thinking, ToolChoice, ToolDefinition};

#[derive(Debug)]
pub struct ApiRequest {
    pub model: String,
    pub system: Option<String>,
    pub messages: Vec<ApiMessage>,
    pub tools: Vec<ToolDefinition>,
    pub tool_choice: ToolChoice,
    pub max_output_tokens: u32,
    pub thinking: Thinking,
    pub thread: Option<ThreadId>,
    pub intent: Intent,
    pub prompt_cache: Option<PromptCache>,
    pub compacted: Option<NativeCompaction>,
    pub compact_at: Option<u64>,
}

#[derive(Debug)]
pub struct ApiMessage {
    pub role: Role,
    pub content: Vec<ApiBlock>,
}

/// As APIs recebem texto no lugar do conteúdo de agentes externos, e nada dos avisos de hook, que
/// são só para a pessoa.
#[derive(Debug)]
pub enum ApiBlock {
    Text {
        text: String,
    },
    Thinking(Reasoning),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
    },
    /// An image inline: its media type and its bytes in base64.
    Image {
        media_type: String,
        data: String,
    },
}

/// What the model reads in place of an image whose bytes did not come with the request, such as
/// one of a model that does not read images.
pub const IMAGE_NOT_SENT: &str = "[An image was attached here, but it was not sent: this model \
does not accept images.]";

/// The image as a `data:` URL, as the `OpenAI` APIs take an inline image.
pub fn data_url(media_type: &str, data: &str) -> String {
    format!("data:{media_type};base64,{data}")
}

impl From<Request> for ApiRequest {
    fn from(request: Request) -> Self {
        let intent = request.intent();
        Self {
            model: request.model,
            system: request.system,
            messages: request
                .messages
                .into_iter()
                .map(|message| ApiMessage {
                    role: message.role,
                    content: model_blocks(&message.content)
                        .into_iter()
                        .map(ApiBlock::from)
                        .collect(),
                })
                .collect(),
            tools: request.tools,
            tool_choice: request.tool_choice,
            max_output_tokens: request.max_output_tokens,
            thinking: request.thinking,
            thread: request.thread,
            intent,
            prompt_cache: request.prompt_cache,
            compacted: request.compacted,
            compact_at: request.compact_at,
        }
    }
}

/// Os blocos de uma mensagem como o provider os lê: o conteúdo externo como texto e sem os avisos,
/// que são só para a pessoa. A impressão de cache faz o hash desta mesma projeção.
///
/// An attachment and the comments go as their text, and an image without its bytes as [`IMAGE_NOT_SENT`].
pub fn model_blocks(content: &[ContentBlock]) -> Vec<ContentBlock> {
    trama_core::external::as_text(content)
        .into_owned()
        .into_iter()
        .filter(ContentBlock::reaches_model)
        .map(|block| match block {
            ContentBlock::Attachment(attachment) => ContentBlock::Text {
                text: attachment.as_model_text(),
            },
            ContentBlock::Comments(comments) => ContentBlock::Text {
                text: comments.as_model_text(),
            },
            ContentBlock::Image(ImageBlock { data: None, .. }) => ContentBlock::Text {
                text: IMAGE_NOT_SENT.to_owned(),
            },
            block => block,
        })
        .collect()
}

impl From<ContentBlock> for ApiBlock {
    fn from(block: ContentBlock) -> Self {
        match block {
            ContentBlock::Text { text } => Self::Text { text },
            ContentBlock::External(_) | ContentBlock::Attachment(_) | ContentBlock::Comments(_) => {
                unreachable!(
                    "a projeção já converteu o conteúdo externo, os anexos e os comentários"
                )
            }
            ContentBlock::Image(ImageBlock {
                media_type, data, ..
            }) => Self::Image {
                media_type,
                data: data.unwrap_or_default(),
            },
            ContentBlock::Hook(_)
            | ContentBlock::Settings(_)
            | ContentBlock::Cache(_)
            | ContentBlock::Machine(_) => {
                unreachable!("a projeção já tirou os avisos")
            }
            ContentBlock::Thinking(thinking) => Self::Thinking(thinking),
            ContentBlock::ToolUse { id, name, input } => Self::ToolUse { id, name, input },
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Self::ToolResult {
                tool_use_id,
                content,
                is_error,
            },
        }
    }
}
