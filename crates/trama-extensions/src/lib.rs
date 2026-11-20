//! As fontes de hooks, skills, plugins e servidores MCP: as settings do Trama, os arquivos do
//! Claude Code, os plugins habilitados e as skills, juntadas e sem repetição (I05, I47 do grill do
//! M4b). O crate só lê e junta; quem roda é o `trama-hooks`, o `trama-mcp` e o runtime.

pub mod homes;

pub use homes::Homes;

pub mod skills;

pub use skills::{Catalog, Skill, SkillDirectory, SkillProblem, SkillSource};
