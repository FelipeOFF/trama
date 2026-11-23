//! Os testes de integração do `trama-acp` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../spike/mod.rs"]
mod spike;

mod agent;
mod auth;
mod cancel;
mod claude_overlay;
mod claude_real;
mod command;
mod command_environment;
mod config;
mod delete;
mod elicitation;
mod environment;
mod failures;
mod fake_agent;
mod gemini_settings;
mod install;
mod mcp_servers;
mod permissions;
mod process;
mod resume;
mod session;
mod session_events;
mod spike_antigravity;
mod spike_claude;
mod spike_gemini;
mod turn;
mod turn_usage;
mod updates;
mod v1;
mod work;
