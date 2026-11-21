//! O motor de hooks: matchers, handlers (`command`, `http`, `prompt`, `mcp_tool`) e o contrato de
//! saída dos hooks do Claude Code (I03, I17 do grill do M4b).
//!
//! [`parse`] lê um bloco `hooks` no schema do Claude Code, e [`Engine::fire`] dispara um evento:
//! roda os hooks dele cujo matcher casa, todos ao mesmo tempo, e devolve o [`Outcome`] com a
//! decisão mais forte, os contextos e os avisos para a pessoa.

pub mod engine;
pub mod hook;
pub mod matcher;
pub mod outcome;
mod process;

pub use engine::{Engine, Firing, REDACTED, Session};
pub use hook::{COMMAND_TIMEOUT, Command, Handler, Hook, Identity, Parsed, Problem, parse};
pub use matcher::{InvalidMatcher, Matcher, Syntax};
pub use outcome::{Decision, Outcome, Refusal};
