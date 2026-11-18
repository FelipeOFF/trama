//! O `_meta.claudeCode` das sessões: o que o Trama pede ao Claude Agent fora do protocolo (G10).
//!
//! As chaves vão em `_meta.claudeCode.options`, que o `claude-agent-acp` repassa ao Claude Agent
//! SDK: `env` entra no ambiente do Claude Code, `extraArgs` vira flags da linha de comando e
//! `settings` se soma às settings da pessoa.

use std::path::{Path, PathBuf};

use crate::SessionSetup;
use serde_json::{Map, Value, json};

/// Os arquivos de instruções que o Claude Code leria nos diretórios acima do checkout.
const ANCESTOR_INSTRUCTIONS: [&str; 5] = [
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    "AGENT.md",
    ".claude/CLAUDE.md",
];

/// O `_meta` de uma sessão da thread no checkout.
pub(crate) fn session(setup: &SessionSetup) -> Map<String, Value> {
    let options = json!({
        "env": {
            "TRAMA_CURRENT_THREAD_ID": setup.thread.to_string(),
            "TRAMA_CLI_INTEGRATION": "acp_agent",
        },
        "extraArgs": {"thinking-display": "summarized"},
        "settings": {"claudeMdExcludes": ancestor_instructions(setup)},
    });
    Map::from_iter([("claudeCode".to_owned(), json!({"options": options}))])
}

/// Os arquivos de instruções de cada diretório acima do checkout, do mais perto à raiz.
fn ancestor_instructions(setup: &SessionSetup) -> Vec<PathBuf> {
    setup
        .checkout
        .ancestors()
        .skip(1)
        .flat_map(|dir| {
            ANCESTOR_INSTRUCTIONS
                .iter()
                .map(move |file| canonical(&dir.join(file)))
        })
        .filter(|path| {
            !path.starts_with(&setup.workspace)
                && !setup.home.as_ref().is_some_and(|home| {
                    path.parent() == Some(home.as_path()) || path.starts_with(home.join(".claude"))
                })
        })
        .collect()
}

/// Resolve também o prefixo existente de um arquivo de instruções ainda ausente.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(mut resolved) = ancestor.canonicalize() {
            for component in path
                .strip_prefix(ancestor)
                .expect("o ancestral é prefixo")
                .components()
            {
                match component {
                    std::path::Component::ParentDir => {
                        resolved.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => resolved.push(other),
                }
            }
            return resolved;
        }
    }
    path.to_owned()
}
