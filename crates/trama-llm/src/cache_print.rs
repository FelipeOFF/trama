//! A impressão de um request para a detecção de quebra do cache (J15, J36): os hashes do que o
//! provider lê, sem guardar nenhum texto do request.

use serde::Serialize;
use sha2::{Digest, Sha256};
use trama_core::{CacheParameters, CachePrint, ContentBlock, Effort, NamedHash};

use crate::Request;

/// O hash curto de um texto: os 8 primeiros bytes do SHA-256, em hexadecimal.
pub fn text_hash(text: &str) -> String {
    short_hash(text.as_bytes())
}

fn short_hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(8)
        .fold(String::new(), |mut hash, byte| {
            use std::fmt::Write;
            let _ = write!(hash, "{byte:02x}");
            hash
        })
}

fn value_hash(value: &impl Serialize) -> String {
    short_hash(&serde_json::to_vec(value).unwrap_or_default())
}

/// A impressão do request: as tools e as mensagens dele, as seções do system prompt já com o hash
/// de cada uma, o esforço pedido e quantos marcadores de compactação a thread tinha.
pub fn cache_print(
    request: &Request,
    system: Vec<NamedHash>,
    effort: Option<Effort>,
    compactions: u32,
) -> CachePrint {
    CachePrint {
        tools: request
            .tools
            .iter()
            .map(|tool| NamedHash {
                name: tool.name.clone(),
                hash: value_hash(tool),
            })
            .collect(),
        system,
        parameters: CacheParameters {
            model: request.model.clone(),
            effort: effort.map(|effort| effort.as_str().to_owned()),
            thinking: serde_json::to_string(&request.thinking).unwrap_or_default(),
            ttl: request.prompt_cache.map(|cache| cache.ttl),
        },
        messages: request
            .messages
            .iter()
            .filter_map(|message| {
                // Como o provider lê a mensagem: o conteúdo externo como texto e sem os avisos.
                let blocks: Vec<_> = trama_core::external::as_text(&message.content)
                    .iter()
                    .filter(|block| {
                        !matches!(
                            block,
                            ContentBlock::Hook(_)
                                | ContentBlock::Settings(_)
                                | ContentBlock::Cache(_)
                        )
                    })
                    .cloned()
                    .collect();
                (!blocks.is_empty()).then(|| value_hash(&(message.role.as_str(), blocks)))
            })
            .collect(),
        compactions,
    }
}
