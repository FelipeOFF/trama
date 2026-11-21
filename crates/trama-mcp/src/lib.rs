//! O cliente MCP do Trama, sobre o `rmcp` (I30): os servidores de uma thread, que conectam em
//! paralelo sem segurar o turno (I34), a busca e a invocação das tools deles (I26), o resultado
//! como o modelo o lê (I33), os resources que a pessoa anexa e o modelo lê (I45), os prompts que a
//! pessoa invoca (I36) e a seção do prompt de sistema com os servidores.
//!
//! Um hook `mcp_tool` chama uma tool pelo nome do servidor e da tool, com a resposta em texto.
//!
//! No meio de uma chamada, um servidor pode perguntar algo à pessoa (I37): a pergunta vai a quem
//! [`Servers::answer_with`] pôs para responder, ou, sem ninguém, é recusada.
//!
//! Um servidor stdio é um processo local que sobe no checkout, com o ambiente que quem declara os
//! servidores dá, e morre quando os servidores são largados. Um servidor por Streamable HTTP
//! recebe os headers declarados em cada request; um que pede OAuth fica indisponível (I29).

mod call;
mod config;
mod connection;
mod elicitation;
pub mod fence;
mod invoke;
mod prompt;
mod prompts;
mod render;
mod resources;
mod search;
mod servers;
mod tool_id;

pub use call::{Called, call};
pub use config::{Launch, ServerConfig, Timeouts, Transport};
pub use elicitation::{
    Answering, Elicitation, ElicitationKind, ElicitationReply, Elicited, Elicitor,
};
pub use fence::{fenced, fenced_as};
pub use invoke::invoke;
pub use prompt::section as prompt_section;
pub use prompts::{McpPrompt, PromptArgument, get_prompt, prompt};
pub use render::{Invoked, MAX_IMAGE_BYTES, MAX_IMAGES};
pub use resources::{LIST_RESOURCES, READ_RESOURCE, attach};
pub use search::{MAX_RESULTS, search};
pub use servers::{Servers, State as ServerState};
pub use tool_id::tool_id;
