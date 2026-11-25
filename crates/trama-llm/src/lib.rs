//! Providers de modelo do Trama.
//!
//! Um [`Provider`] recebe um [`Request`] com o transcript e devolve a resposta aos pedaços num
//! [`EventStream`]. O stream termina sempre com um [`StreamEvent::End`]: concluído, cancelado ou
//! com falha, com os blocos que chegaram e o uso.
//!
//! As falhas temporárias são repetidas dentro do stream, conforme a [`RetryPolicy`]: cada nova
//! tentativa vem depois de um [`StreamEvent::Retrying`], que manda descartar o parcial.
//!
//! O crate é assíncrono, sobre tokio: [`Provider::stream`] precisa ser chamado dentro de um
//! runtime tokio, porque a resposta é lida numa task própria.

pub mod anthropic;
mod api_request;
mod cache_print;
mod catalog;
mod chat;
pub mod chatgpt;
mod compaction;
mod content;
pub mod copilot;
pub mod credentials;
pub mod custom;
mod event;
mod failure;
pub mod gemini;
pub mod grok;
mod headers;
mod http;
pub mod login;
pub mod openai;
pub mod opencode;
pub mod openrouter;
pub mod pricing;
mod provider;
mod request_credential;
mod retry;
mod sse;
mod stream;
mod tool_use;

pub use anthropic::Anthropic;
pub use api_request::IMAGE_NOT_SENT;
pub use cache_print::{cache_print, text_hash};
pub use catalog::{Api, Effort, Model, ModelsFuture, ThinkingMode};
pub use chatgpt::ChatGpt;
pub use compaction::COMPACTION_PROMPT;
pub use copilot::Copilot;
pub use event::{Failure, Outcome, StreamEnd, StreamEvent};
pub use gemini::Gemini;
pub use grok::Grok;
pub use openai::OpenAi;
pub use opencode::OpenCode;
pub use openrouter::OpenRouter;
pub use provider::{
    CacheMode, Intent, PromptCache, Provider, Request, Thinking, ToolChoice, ToolDefinition,
    UnsupportedToolChoice,
};
pub use retry::RetryPolicy;
pub use stream::EventStream;
/// O sinal de cancelamento que [`Provider::stream`] recebe.
pub use tokio_util::sync::CancellationToken;
pub use trama_core::Purpose;
