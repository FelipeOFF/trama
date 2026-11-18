//! A tradução dos `session/update` do ACP v2 em eventos externos do Trama (G03).

use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema;
use trama_core::external::{ExternalContent, ExternalEvent, MessageKind};

/// O evento externo de um update, ou `None` quando o update não muda o conteúdo do turno.
///
/// O `state_update` não passa por aqui: quem decide o fim do turno é o turno.
pub(crate) fn translate(update: schema::SessionUpdate) -> Option<ExternalEvent> {
    use schema::SessionUpdate as Update;
    match update {
        Update::UserMessageChunk(chunk) => message_chunk(MessageKind::User, chunk),
        Update::AgentMessageChunk(chunk) => message_chunk(MessageKind::Agent, chunk),
        Update::AgentThoughtChunk(chunk) => message_chunk(MessageKind::Thought, chunk),
        Update::UserMessage(message) => {
            whole_message(MessageKind::User, message.message_id, message.content)
        }
        Update::AgentMessage(message) => {
            whole_message(MessageKind::Agent, message.message_id, message.content)
        }
        Update::AgentThought(message) => {
            whole_message(MessageKind::Thought, message.message_id, message.content)
        }
        _ => None,
    }
}

fn message_chunk(kind: MessageKind, chunk: schema::ContentChunk) -> Option<ExternalEvent> {
    Some(ExternalEvent::MessageChunk {
        kind,
        message_id: chunk.message_id.to_string(),
        content: content(chunk.content)?,
    })
}

/// Uma mensagem inteira. Conteúdo ausente não muda a mensagem; `null` a esvazia.
fn whole_message(
    kind: MessageKind,
    message_id: schema::MessageId,
    content: MaybeUndefined<Vec<schema::ContentBlock>>,
) -> Option<ExternalEvent> {
    let content = match content {
        MaybeUndefined::Undefined => return None,
        MaybeUndefined::Null => Vec::new(),
        MaybeUndefined::Value(blocks) => blocks.into_iter().filter_map(self::content).collect(),
    };
    Some(ExternalEvent::Message {
        kind,
        message_id: message_id.to_string(),
        content,
    })
}

/// Um bloco de conteúdo do ACP no formato do Trama; o que o Trama não mostra fica de fora.
pub(crate) fn content(block: schema::ContentBlock) -> Option<ExternalContent> {
    use schema::ContentBlock as Block;
    use schema::EmbeddedResourceResource as Resource;
    let content = match block {
        Block::Text(text) => ExternalContent::Text { text: text.text },
        Block::Image(image) => ExternalContent::Image {
            mime_type: image.mime_type.to_string(),
            data: image.data,
            uri: image.uri,
        },
        Block::Audio(audio) => ExternalContent::Audio {
            mime_type: audio.mime_type.to_string(),
            data: audio.data,
        },
        Block::ResourceLink(link) => ExternalContent::ResourceLink {
            uri: link.uri,
            name: link.name,
            title: link.title,
            description: link.description,
            mime_type: link.mime_type.map(|mime_type| mime_type.to_string()),
            size: link.size,
        },
        Block::Resource(embedded) => match embedded.resource {
            Resource::TextResourceContents(resource) => ExternalContent::TextResource {
                uri: resource.uri,
                mime_type: resource.mime_type.map(|mime_type| mime_type.to_string()),
                text: resource.text,
            },
            Resource::BlobResourceContents(resource) => ExternalContent::BlobResource {
                uri: resource.uri,
                mime_type: resource.mime_type.map(|mime_type| mime_type.to_string()),
                blob: resource.blob,
            },
            _ => return skipped("an embedded resource"),
        },
        _ => return skipped("a content block"),
    };
    Some(content)
}

fn skipped(what: &str) -> Option<ExternalContent> {
    tracing::warn!("skipped {what} of a kind the Trama does not show");
    None
}
