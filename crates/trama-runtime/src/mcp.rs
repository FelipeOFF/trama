//! O MCP do turno de provider (I21, I25, I34, I35): os servidores de `mcp.servers` de cada
//! thread, que conectam quando o runtime começa a thread, e as tools que o modelo vê.
//!
//! Os servidores de uma thread ficam com o runtime enquanto ele vive, para os turnos seguintes
//! da thread no mesmo processo; cada rodada confere as settings dela e conecta ou derruba o que
//! mudou (H53). Sem servidor, ou com `mcp.enabled` desligado, o turno não tem as tools MCP.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use trama_core::ThreadId;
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
    /// Os servidores de `mcp.servers`, em ordem de nome.
    pub servers: Vec<ServerConfig>,
    pub timeouts: Timeouts,
}

impl Default for McpSettings {
    /// O MCP ligado, sem servidor e com os tempos padrão.
    fn default() -> Self {
        Self {
            enabled: true,
            servers: Vec::new(),
            timeouts: Timeouts::default(),
        }
    }
}

/// Um servidor como as settings o declaram.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    #[serde(rename = "type", default)]
    kind: Option<Kind>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Stdio,
}

impl McpSettings {
    /// O MCP das settings; um servidor sem `command` ou com um nome que não dá id de tool é
    /// recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let defaults = Timeouts::default();
        let timeouts = Timeouts {
            connect: millis(settings, "connect_timeout_ms", defaults.connect)?,
            request: millis(settings, "request_timeout_ms", defaults.request)?,
            stdio_idle: millis(settings, "stdio_idle_timeout_ms", defaults.stdio_idle)?,
            max_reconnects: settings
                .get_at(&[SECTION, "max_reconnects"])?
                .unwrap_or(defaults.max_reconnects),
        };
        let servers = settings
            .keys(&format!("{SECTION}.servers"))
            .iter()
            .filter_map(|name| declared(settings, name).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            enabled: settings.get_at(&[SECTION, "enabled"])?.unwrap_or(true),
            servers,
            timeouts,
        })
    }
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

fn declared(settings: &Settings, name: &str) -> Result<Option<ServerConfig>, SettingsError> {
    let path = [SECTION, "servers", name];
    settings
        .get_at::<Declaration>(&path)?
        .map(|declaration| server(settings, &path, declaration))
        .transpose()
}

/// O servidor da declaração em `path`, ou o problema dela.
fn server(
    settings: &Settings,
    path: &[&str; 3],
    declaration: Declaration,
) -> Result<ServerConfig, SettingsError> {
    let name = path[2];
    let key = path.join(".");
    let invalid = |message: &str| SettingsError::invalid(&key, settings.origin(path), message);
    if trama_mcp::tool_id(name, "tool").is_none() {
        return Err(invalid(
            "o nome do servidor MCP precisa ter uma letra ou um número ASCII",
        ));
    }
    let Some(command) = declaration
        .command
        .filter(|command| !command.trim().is_empty())
    else {
        return Err(invalid(
            "o `command` precisa dizer o executável do servidor",
        ));
    };
    match declaration.kind {
        None | Some(Kind::Stdio) => {}
    }
    Ok(ServerConfig {
        name: name.to_owned(),
        transport: Transport::Stdio {
            command,
            args: declaration.args,
            env: declaration.env,
        },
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
