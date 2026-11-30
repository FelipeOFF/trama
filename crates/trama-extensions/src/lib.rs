//! As fontes de hooks, skills, plugins e servidores MCP: as settings do Trama, os arquivos do
//! Claude Code, os plugins habilitados e as skills, juntadas e sem repetição (I05, I47 do grill do
//! M4b). O crate só lê e junta; quem roda é o `trama-hooks`, o `trama-mcp` e o runtime.

pub mod claude_code;
pub mod homes;
pub mod hooks;
pub mod managed;
pub mod mcp;
pub mod plugins;
pub mod tool_names;

pub use claude_code::{ClaudeFile, ClaudeFiles, ClaudeProblem, ClaudeRead, ClaudeSettings};
pub use homes::Homes;
pub use hooks::{HookCatalog, HookOrigin, HookProblem, SourcedHook};
pub use managed::Managed;
pub use mcp::{Headers, McpCatalog, McpEndpoint, McpOrigin, McpRefusal, McpServer, McpSource};
pub use plugins::{Plugin, PluginCommand, PluginOption, PluginProblem, Plugins};

pub mod skills;

pub use skills::{
    BUILTIN_LAND_SKILL, Catalog, Skill, SkillAction, SkillDirectory, SkillProblem, SkillSource,
    builtin_land_skill, builtin_skill,
};
