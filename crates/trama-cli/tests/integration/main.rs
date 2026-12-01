//! Os testes de integração do `trama-cli` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;

mod anthropic_real;
mod antigravity_real;
mod app_socket;
mod auth;
mod cache_break;
mod checkout_threads;
mod claude_agent;
mod claude_agent_children;
mod claude_agent_real;
mod claude_agent_requests;
mod declared_agent;
mod environment_connections;
mod environment_preflight;
mod environment_server;
mod environment_tools;
mod environments;
mod hook_sources;
mod hooks;
mod import_delta;
mod interrupt;
mod isolation;
mod machine_load;
mod mcp;
mod mcp_cli;
mod mcp_elicitation;
mod model;
mod native_subagents;
mod output_redaction;
mod plugins;
mod prompt_hooks;
mod queue;
mod references;
mod run;
mod sandbox;
mod secret;
mod session_hooks;
mod settings;
mod skills;
mod ssh_real;
mod thread_title;
mod threads;
mod usage;
mod usage_json;
mod usage_threads;
mod virtual_workspace;
mod waiting;
