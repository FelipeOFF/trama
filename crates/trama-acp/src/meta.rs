//! O `_meta.claudeCode` das sessões: o que o Trama pede ao Claude Agent fora do protocolo (G10).
//!
//! As chaves vão em `_meta.claudeCode.options`, que o `claude-agent-acp` repassa ao Claude Agent
//! SDK: `env` entra no ambiente do Claude Code, `extraArgs` vira flags da linha de comando e
//! `settings` se soma às settings da pessoa.

use std::path::Path;

use serde_json::{Map, Value, json};
use trama_core::ThreadId;

/// Os arquivos de instruções que o Claude Code leria nos diretórios acima do checkout.
const ANCESTOR_INSTRUCTIONS: [&str; 4] = [
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    ".claude/CLAUDE.md",
];

/// O `_meta` de uma sessão da thread no checkout.
pub(crate) fn session(thread: ThreadId, checkout: &Path) -> Map<String, Value> {
    let options = json!({
        "env": {
            "TRAMA_CURRENT_THREAD_ID": thread.to_string(),
            "TRAMA_CLI_INTEGRATION": "acp_agent",
        },
        "extraArgs": {"thinking-display": "summarized"},
        "settings": {"claudeMdExcludes": ancestor_instructions(checkout)},
    });
    Map::from_iter([("claudeCode".to_owned(), json!({"options": options}))])
}

/// Os arquivos de instruções de cada diretório acima do checkout, do mais perto à raiz.
fn ancestor_instructions(checkout: &Path) -> Vec<String> {
    checkout
        .ancestors()
        .skip(1)
        .flat_map(|dir| {
            ANCESTOR_INSTRUCTIONS
                .iter()
                .map(move |file| dir.join(file).to_string_lossy().into_owned())
        })
        .collect()
}
