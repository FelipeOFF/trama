//! Os testes de integração do `trama-runtime` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;

mod acp_agents_overlay;
mod auth;
mod claude_agent;
mod claude_agent_children;
mod claude_agent_lease;
mod claude_agent_lifecycle;
mod claude_agent_overlay;
mod claude_agent_requests;
mod claude_agent_sessions;
mod claude_agent_titles;
mod compact_model_hooks;
mod compaction;
mod config_instruction_hooks;
mod declared_agents;
mod default_model;
mod edit_tools;
mod existing_thread;
mod fetch;
mod hook_secrets;
mod hook_sources;
mod hooks;
mod instance;
mod jev_compaction;
mod key_file;
mod lease;
mod mcp;
mod mcp_elicitation;
mod mcp_hooks;
mod mcp_prompts;
mod mcp_resources;
mod mcp_secrets;
mod mcp_sources;
mod model;
mod nested_instructions;
mod plugins;
mod prompt_handler;
mod prompt_hooks;
mod provider_turn;
mod providers;
mod queue;
mod read_tools;
mod repeat_tools;
mod retry_tools;
mod secret_redaction;
mod secrets;
mod session_hooks;
mod settings;
mod settings_reload;
mod settings_schema;
mod settings_tool;
mod skill_commands;
mod skill_hooks;
mod skills;
mod system_prompt;
mod terminal;
mod thread_title;
mod threads;
mod tool_outputs;
mod turn_end_hooks;
mod waiting;
