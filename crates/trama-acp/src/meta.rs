//! O `_meta.claudeCode` das sessões: o que o Trama pede ao Claude Agent fora do protocolo (G10).
//!
//! As chaves vão em `_meta.claudeCode.options`, que o `claude-agent-acp` repassa ao Claude Agent
//! SDK: `env` entra no ambiente do Claude Code, `extraArgs` vira flags da linha de comando,
//! `settings` é a camada de flag, que se soma às settings da pessoa, `managedSettings` é a camada
//! de quem embute o Claude Code e `plugins` traz plugins locais da sessão. A [`ClaudeOverlay`] da
//! sessão vai nessas três últimas (I49, I58, I60).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::SessionSetup;
use serde_json::{Map, Value, json};

/// O que o Trama sobrepõe ao Claude Agent numa sessão (I49, I58, I60, ADR 0006). O padrão não
/// muda nada.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeOverlay {
    /// A trava `managedSettings.strictPluginOnlyCustomization: ["mcp"]`: o agente para de ler os
    /// servidores do `~/.claude.json` e do `.mcp.json`, e ficam os dos plugins, os conectores e
    /// os da sessão.
    pub mcp_lock: bool,
    /// Os hooks da camada de flag, no schema do Claude Code, por evento.
    pub hooks: Map<String, Value>,
    /// O `disableAllHooks` da camada de flag, quando o Trama o define.
    pub disable_all_hooks: Option<bool>,
    /// O `enabledPlugins` da camada de flag, pelo id `nome@marketplace`.
    pub enabled_plugins: BTreeMap<String, bool>,
    /// Os servidores negados pelo nome, no `deniedMcpServers` da camada de flag.
    pub denied_mcp_servers: Vec<String>,
    /// Os servidores do `.mcp.json` tirados pelo nome, no `disabledMcpjsonServers`.
    pub disabled_mcpjson_servers: Vec<String>,
    /// O `allowedHttpHookUrls` da camada de flag, quando o Trama o define.
    pub allowed_http_hook_urls: Option<Vec<String>>,
    /// O `httpHookAllowedEnvVars` da camada de flag, quando o Trama o define.
    pub http_hook_allowed_env_vars: Option<Vec<String>>,
    /// As pastas dos plugins locais da sessão, como o das skills do Trama.
    pub plugins: Vec<PathBuf>,
}

impl ClaudeOverlay {
    /// Acrescenta a sobreposição às `options` do `_meta`.
    fn apply(&self, options: &mut Map<String, Value>) {
        if let Some(Value::Object(settings)) = options.get_mut("settings") {
            self.flag_layer(settings);
        }
        if self.mcp_lock {
            options.insert(
                "managedSettings".to_owned(),
                json!({"strictPluginOnlyCustomization": ["mcp"]}),
            );
        }
        if !self.plugins.is_empty() {
            let plugins: Vec<Value> = self
                .plugins
                .iter()
                .map(|path| json!({"type": "local", "path": path}))
                .collect();
            options.insert("plugins".to_owned(), Value::Array(plugins));
        }
    }

    fn flag_layer(&self, settings: &mut Map<String, Value>) {
        let mut put = |key: &str, value: Value| {
            settings.insert(key.to_owned(), value);
        };
        if !self.hooks.is_empty() {
            put("hooks", Value::Object(self.hooks.clone()));
        }
        if let Some(disabled) = self.disable_all_hooks {
            put("disableAllHooks", json!(disabled));
        }
        if !self.enabled_plugins.is_empty() {
            put("enabledPlugins", json!(self.enabled_plugins));
        }
        if !self.denied_mcp_servers.is_empty() {
            let denied: Vec<Value> = self
                .denied_mcp_servers
                .iter()
                .map(|name| json!({"serverName": name}))
                .collect();
            put("deniedMcpServers", Value::Array(denied));
        }
        if !self.disabled_mcpjson_servers.is_empty() {
            put(
                "disabledMcpjsonServers",
                json!(self.disabled_mcpjson_servers),
            );
        }
        if let Some(urls) = &self.allowed_http_hook_urls {
            put("allowedHttpHookUrls", json!(urls));
        }
        if let Some(names) = &self.http_hook_allowed_env_vars {
            put("httpHookAllowedEnvVars", json!(names));
        }
    }
}

/// Os arquivos de instruções que o Claude Code leria nos diretórios acima do checkout.
const ANCESTOR_INSTRUCTIONS: [&str; 5] = [
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    "AGENT.md",
    ".claude/CLAUDE.md",
];

/// O `_meta` de uma sessão da thread no checkout.
pub fn session(setup: &SessionSetup) -> Map<String, Value> {
    let options = json!({
        "env": {
            "TRAMA_CURRENT_THREAD_ID": setup.thread.to_string(),
            "TRAMA_CLI_INTEGRATION": "acp_agent",
        },
        "extraArgs": {"thinking-display": "summarized"},
        "settings": {"claudeMdExcludes": ancestor_instructions(setup)},
    });
    let mut options = match options {
        Value::Object(options) => options,
        _ => Map::new(),
    };
    setup.claude.apply(&mut options);
    Map::from_iter([("claudeCode".to_owned(), json!({"options": options}))])
}

/// Os arquivos de instruções de cada diretório acima do checkout, do mais perto à raiz.
fn ancestor_instructions(setup: &SessionSetup) -> Vec<PathBuf> {
    let personal: Vec<PathBuf> = setup
        .home
        .iter()
        .flat_map(|home| ANCESTOR_INSTRUCTIONS.map(|file| canonical(&home.join(file))))
        .collect();
    let personal_directory = setup
        .home
        .as_ref()
        .map(|home| canonical(&home.join(".claude")));
    setup
        .checkout
        .ancestors()
        .skip(1)
        .filter(|dir| !dir.starts_with(&setup.workspace))
        .flat_map(|dir| {
            ANCESTOR_INSTRUCTIONS
                .iter()
                .map(move |file| canonical(&dir.join(file)))
        })
        .filter(|path| {
            !path.starts_with(&setup.workspace)
                && !personal.contains(path)
                && !personal_directory
                    .as_ref()
                    .is_some_and(|dir| path.starts_with(dir))
        })
        .collect()
}

/// Resolve também o prefixo existente de um arquivo de instruções ainda ausente.
pub fn canonical(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(mut resolved) = ancestor.canonicalize()
            && let Ok(suffix) = path.strip_prefix(ancestor)
        {
            for component in suffix.components() {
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
