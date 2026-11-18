#![cfg(test)]

//! O executável do agente indicado por `TRAMA_CLAUDE_ACP_EXECUTABLE`.

use std::ffi::OsStr;

use trama_acp::{AgentCommand, RelativeExecutable};

#[test]
fn an_absolute_override_points_the_agent_executable() {
    let command = AgentCommand::from_override(OsStr::new("/opt/claude/claude-agent-acp"));

    assert_eq!(
        command.unwrap().program,
        std::path::PathBuf::from("/opt/claude/claude-agent-acp")
    );
}

#[test]
fn a_relative_override_is_refused_with_the_reason() {
    let refused = AgentCommand::from_override(OsStr::new("bin/claude-agent-acp")).unwrap_err();

    assert_eq!(refused, RelativeExecutable("bin/claude-agent-acp".into()));
    assert_eq!(
        refused.to_string(),
        "TRAMA_CLAUDE_ACP_EXECUTABLE precisa ser um caminho absoluto, e não `bin/claude-agent-acp`"
    );
}
