//! O motor de hooks: matchers, o `if`, handlers (`command`, `http`, `prompt`, `mcp_tool`) e o
//! contrato de saída dos hooks do Claude Code (I03, I17 do grill do M4b).
//!
//! [`parse`] lê um bloco `hooks` no schema do Claude Code, e [`Engine::fire`] dispara um evento:
//! roda os hooks dele cujo matcher e cujo `if` casam, todos ao mesmo tempo, e devolve o
//! [`Outcome`] com a decisão mais forte, os contextos e os avisos para a pessoa. Os hooks em
//! segundo plano deixam o que responderem para [`Engine::take_later`].

mod background;
pub mod block;
mod contract;
mod deadline;
pub mod engine;
pub mod hook;
mod http;
mod limit;
pub mod matcher;
mod mcp;
pub mod outcome;
mod policy;
mod process;
mod prompt;
pub mod rule;

pub use background::Later;
pub use engine::{
    Engine, Firing, REDACTED, SecretRequest, SecretSource, SecretValue, Session, StatusSink,
    Tracked,
};
pub use hook::{
    AGENT_TIMEOUT, COMMAND_TIMEOUT, Command, DISPLAY_TIMEOUT, Handler, Hook, Http, Identity,
    McpTool, OnFailure, Parsed, Problem, Prompt, Provenance, Run, SESSION_END_BUDGET,
    SESSION_END_MAX, SHORT_TIMEOUT, Shell, parse,
};
pub use http::{HeaderValues, replace_header_variables};
pub use limit::{PREVIEW, TEXT_LIMIT};
pub use matcher::{InvalidMatcher, Matcher, Syntax};
pub use mcp::{McpAnswer, McpReply, McpRequest, McpSource};
pub use outcome::{Decision, Outcome, Refusal};
pub use policy::HttpPolicy;
pub use prompt::{PROMPT_LIMIT, PROMPT_SYSTEM, PromptReply, PromptRequest, PromptSource};
pub use rule::{InvalidRule, MCP_PREFIX, Place, Rule};
