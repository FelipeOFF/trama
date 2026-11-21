//! O MCP do turno de provider (I21, I25, I34, I35): os servidores de `mcp.servers` de cada
//! thread, stdio ou por Streamable HTTP, que conectam quando o runtime começa a thread, e as tools
//! que o modelo vê.
//!
//! Os servidores de uma thread ficam com o runtime enquanto ele vive, para os turnos seguintes
//! da thread no mesmo processo; cada rodada confere as settings dela e conecta ou derruba o que
//! mudou (H53). Sem servidor, ou com `mcp.enabled` desligado, o turno não tem as tools MCP.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use trama_core::ThreadId;
use trama_extensions::{McpEndpoint, McpRefusal};
use trama_llm::credentials::credential_env_vars;
use trama_mcp::{Launch, ServerConfig, Servers, Timeouts, Transport};

use crate::runtime::Inner;
use crate::tools::{self, ToolSet};
use crate::{Settings, SettingsError};

/// A seção das settings do MCP.
pub const SECTION: &str = "mcp";

/// O que as settings decidem do MCP de um turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSettings {
    /// O `mcp.enabled`.
    pub enabled: bool,
    /// Os servidores de `mcp.servers`, em ordem de nome, cada um com a entrada inteira do arquivo
    /// mais forte que o declara, sem mesclar campos com a dos outros arquivos (I27).
    pub servers: Vec<ServerConfig>,
    pub timeouts: Timeouts,
    /// Os servidores declarados que ficam de fora, como um SSE, cada um com o arquivo e o
    /// motivo.
    pub left_out: Vec<String>,
}

impl Default for McpSettings {
    /// O MCP ligado, sem servidor e com os tempos padrão.
    fn default() -> Self {
        Self {
            enabled: true,
            servers: Vec::new(),
            timeouts: Timeouts::default(),
            left_out: Vec::new(),
        }
    }
}

impl McpSettings {
    /// O MCP das settings. Um servidor que não vale, ou com um nome que não dá id de tool, é
    /// recusado com a chave dele; um de um transporte que o Trama não fala fica de fora, com um
    /// aviso.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let defaults = Timeouts::default();
        let timeouts = Timeouts {
            connect: millis(settings, "connect_timeout_ms", defaults.connect)?,
            request: millis(settings, "request_timeout_ms", defaults.request)?,
            stdio_idle: millis(settings, "stdio_idle_timeout_ms", defaults.stdio_idle)?,
            http_idle: millis(settings, "http_idle_timeout_ms", defaults.http_idle)?,
            max_reconnects: settings
                .get_at(&[SECTION, "max_reconnects"])?
                .unwrap_or(defaults.max_reconnects),
        };
        let mut read = Self {
            enabled: settings.get_at(&[SECTION, "enabled"])?.unwrap_or(true),
            timeouts,
            ..Self::default()
        };
        for name in settings.keys(&format!("{SECTION}.servers")) {
            let path = [SECTION, "servers", name.as_str()];
            if let Some((declaration, file)) = settings.strongest_at(&path) {
                read.declare(&path, declaration, file)?;
            }
        }
        Ok(read)
    }

    /// Acrescenta o servidor da declaração em `path`, que veio de `file`, ou o deixa de fora.
    fn declare(
        &mut self,
        path: &[&str; 3],
        declaration: &Value,
        file: Option<&Path>,
    ) -> Result<(), SettingsError> {
        let name = path[2];
        match server(name, declaration) {
            Ok(server) => self.servers.push(server),
            Err(McpRefusal::Unsupported(reason)) => {
                self.left_out.push(left_out(name, file, &reason));
            }
            Err(McpRefusal::Invalid(message)) => {
                return Err(SettingsError::invalid(&path.join("."), file, message));
            }
        }
        Ok(())
    }
}

/// O aviso de um servidor que fica de fora.
fn left_out(name: &str, file: Option<&Path>, reason: &str) -> String {
    let place = file.map_or_else(
        || "nos valores dados na hora".to_owned(),
        |file| format!("em {}", file.display()),
    );
    format!("o servidor MCP `{name}` {place} fica de fora: {reason}")
}

/// O prazo da chave, em milissegundos; 0 é sem prazo.
fn millis(
    settings: &Settings,
    key: &str,
    default: Option<Duration>,
) -> Result<Option<Duration>, SettingsError> {
    Ok(match settings.get_at::<u64>(&[SECTION, key])? {
        None => default,
        Some(0) => None,
        Some(millis) => Some(Duration::from_millis(millis)),
    })
}

/// O servidor da declaração, ou por que ela não dá um.
fn server(name: &str, declaration: &Value) -> Result<ServerConfig, McpRefusal> {
    if trama_mcp::tool_id(name, "tool").is_none() {
        return Err(McpRefusal::Invalid(
            "o nome do servidor MCP precisa ter uma letra ou um número ASCII".to_owned(),
        ));
    }
    let transport = match McpEndpoint::parse(declaration)? {
        McpEndpoint::Stdio { command, args, env } => Transport::Stdio { command, args, env },
        McpEndpoint::Http { url, headers } => Transport::Http { url, headers },
    };
    Ok(ServerConfig {
        name: name.to_owned(),
        transport,
    })
}

/// Os servidores MCP das threads que o runtime executa.
#[derive(Debug, Default)]
pub struct McpThreads {
    threads: Mutex<HashMap<ThreadId, Arc<Servers>>>,
}

impl McpThreads {
    /// Os servidores da thread com as settings do turno: os novos começam a conectar, sem
    /// esperar. `None` com o MCP desligado ou sem servidor, e os servidores que a thread tinha
    /// caem.
    fn reconcile(
        &self,
        thread: ThreadId,
        settings: &McpSettings,
        launch: impl FnOnce() -> Launch,
    ) -> Option<Arc<Servers>> {
        let mut threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        if !settings.enabled || settings.servers.is_empty() {
            let dropped = threads.remove(&thread);
            drop(threads);
            drop(dropped);
            return None;
        }
        let servers = Arc::clone(
            threads
                .entry(thread)
                .or_insert_with(|| Arc::new(Servers::new(launch()))),
        );
        drop(threads);
        servers.reconcile(settings.servers.clone(), settings.timeouts);
        Some(servers)
    }

    /// Os servidores que um prompt já conectou para a thread que ele abriu passam a ser os dela.
    pub fn adopt(&self, thread: ThreadId, servers: Arc<Servers>) {
        let mut threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        threads.entry(thread).or_insert(servers);
    }
}

/// Os servidores com que um prompt lê os resources que cita (I39): os da thread, que ficam com
/// ela, ou, sem a thread, que ainda vai nascer, servidores novos, que [`McpThreads::adopt`] entrega
/// a ela. `None` com o MCP desligado ou sem servidor.
pub fn prompt_servers(
    inner: &Inner,
    thread: Option<ThreadId>,
    root: &Path,
    settings: &McpSettings,
) -> Option<Arc<Servers>> {
    if let Some(thread) = thread {
        return inner
            .mcp
            .reconcile(thread, settings, || launch(inner, root));
    }
    if !settings.enabled || settings.servers.is_empty() {
        return None;
    }
    let servers = Arc::new(Servers::new(launch(inner, root)));
    servers.reconcile(settings.servers.clone(), settings.timeouts);
    Some(servers)
}

/// As tools do turno: as nativas que o modelo vê e, com servidores MCP, as duas do MCP, que leem
/// os servidores da thread. Devolve também os servidores, para o prompt de sistema.
pub fn turn_tools(
    inner: &Inner,
    thread: ThreadId,
    root: &Path,
    settings: &McpSettings,
    freeform: bool,
) -> (Arc<ToolSet>, Option<Arc<Servers>>) {
    let native = inner.tools.for_model(freeform);
    let servers = inner
        .mcp
        .reconcile(thread, settings, || launch(inner, root));
    let tools = match &servers {
        Some(servers) => native.with(tools::mcp_tools(
            Arc::clone(servers),
            inner.instance.thread_files(thread),
        )),
        None => native,
    };
    (Arc::new(tools), servers)
}

/// De onde os servidores stdio da thread sobem: a raiz do checkout, com o ambiente do processo
/// sem as credenciais dos providers, como o do terminal, a pasta home do runtime e o
/// `CLAUDE_PROJECT_DIR`, que os servidores do Claude Code recebem.
fn launch(inner: &Inner, root: &Path) -> Launch {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !credential(name))
        .collect();
    if let Some(home) = &inner.home {
        env.push((OsString::from("HOME"), home.clone().into_os_string()));
    }
    env.push((
        OsString::from("CLAUDE_PROJECT_DIR"),
        root.as_os_str().to_owned(),
    ));
    Launch {
        cwd: root.to_path_buf(),
        env,
    }
}

fn credential(name: &OsStr) -> bool {
    credential_env_vars().any(|var| name == OsStr::new(var))
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
