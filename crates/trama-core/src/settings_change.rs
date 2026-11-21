//! O aviso de uma mudança nas settings que decidem o que roda fora do modelo (I46 do grill do
//! M4b).
//!
//! Uma mudança num arquivo de settings do Trama, ou num arquivo do Claude Code de onde o Trama lê
//! hooks e servidores, nos hooks, no `disableAllHooks` ou nos servidores MCP vira um aviso, com o
//! valor novo de cada chave, para a pessoa ver o comando que vai rodar. O aviso fica no transcript,
//! num bloco que o modelo não lê, e sai para quem acompanha o turno.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Uma mudança num arquivo de settings, nas chaves dos hooks e dos servidores MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsChange {
    /// O arquivo de settings que mudou.
    pub file: PathBuf,
    /// O escopo do arquivo.
    pub scope: SettingsChangeScope,
    /// As chaves que mudaram: cada evento de `hooks`, o `disableAllHooks` e cada servidor de
    /// `mcp.servers`, ou do `mcpServers` num arquivo do Claude Code, nesta ordem.
    pub keys: Vec<ChangedSetting>,
    /// Se um hook `ConfigChange` barrou a mudança, e o Trama seguiu com a versão anterior do
    /// arquivo.
    #[serde(default)]
    pub barred: bool,
}

/// O arquivo de settings de uma mudança.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsChangeScope {
    /// O `settings.json` do diretório da instância.
    Instance,
    /// O `.trama/settings.json` do workspace.
    Workspace,
    /// Um arquivo do usuário no Claude Code: o `~/.claude/settings.json` ou o `mcpServers` do topo
    /// do `~/.claude.json`.
    ClaudeUser,
    /// Um arquivo do projeto no Claude Code: o `.claude/settings.json` ou o `.mcp.json` do
    /// checkout.
    ClaudeProject,
    /// Um arquivo local do Claude Code: o `.claude/settings.local.json` do checkout ou o escopo
    /// local do `~/.claude.json`.
    ClaudeLocal,
}

/// Uma chave que mudou e o valor novo dela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedSetting {
    /// A chave, como `hooks.PreToolUse`, `disableAllHooks` ou `mcp.servers.docs`.
    pub key: String,
    /// O valor novo, com o que pode trazer um token redigido; `None` quando a chave saiu do
    /// arquivo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[cfg(test)]
#[path = "settings_change_tests.rs"]
mod tests;
