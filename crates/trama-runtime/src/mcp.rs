//! O MCP do turno de provider (I21, I25, I27, I34, I35, I47): os servidores de cada thread,
//! stdio ou por Streamable HTTP, que conectam quando o runtime começa a thread, e as tools que o
//! modelo vê. Os de `mcp.servers` se somam aos do Claude Code e dos plugins habilitados, cada nome
//! com a entrada inteira da fonte mais próxima e cada endpoint uma vez.
//!
//! Os servidores de uma thread ficam com o runtime enquanto ele vive, para os turnos seguintes
//! da thread no mesmo processo; cada rodada confere as settings dela e conecta ou derruba o que
//! mudou (H53). Sem servidor, ou com `mcp.enabled` desligado, o turno não tem as tools MCP.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use trama_core::ThreadId;
use trama_extensions::mcp::claude_sources as mcp_sources;
use trama_extensions::{
    ClaudeSettings, Homes, McpCatalog, McpEndpoint, McpOrigin, McpRefusal, McpServer, McpSource,
};
use trama_llm::credentials::credential_env_vars;
use trama_mcp::{Launch, ServerConfig, Servers, Timeouts, Transport};

use crate::plugins::PluginSettings;
use crate::runtime::Inner;
use crate::tools::{self, ToolSet};
use crate::{Runtime, RuntimeError, Settings, SettingsError, SettingsScope};

/// A seção das settings do MCP.
pub const SECTION: &str = "mcp";

/// A setting que tira servidores do `.mcp.json` pelo nome, como no Claude Code (I28).
pub const DISABLED_MCPJSON_SERVERS_SETTING: &str =
    trama_extensions::claude_code::DISABLED_MCPJSON_SERVERS;

/// O que as settings decidem do MCP de um turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSettings {
    /// O `mcp.enabled`.
    pub enabled: bool,
    /// Os servidores de `mcp.servers`, os do workspace e depois os da instância, em ordem de nome,
    /// cada um com a entrada inteira do arquivo mais forte que o declara, sem mesclar campos com a
    /// dos outros arquivos (I27).
    pub servers: Vec<McpServer>,
    pub timeouts: Timeouts,
    /// Os servidores declarados que ficam de fora, como um SSE, cada um com o arquivo e o
    /// motivo.
    pub left_out: Vec<String>,
    /// O [`DISABLED_MCPJSON_SERVERS_SETTING`] de todos os arquivos.
    disabled: Vec<String>,
    /// O que as settings decidem dos plugins; `None` com as fontes do Claude Code desligadas, em
    /// que só valem os servidores das settings do Trama.
    plugins: Option<PluginSettings>,
}

impl Default for McpSettings {
    /// O MCP ligado, sem servidor e com os tempos padrão.
    fn default() -> Self {
        Self {
            enabled: true,
            servers: Vec::new(),
            timeouts: Timeouts::default(),
            left_out: Vec::new(),
            disabled: Vec::new(),
            plugins: None,
        }
    }
}

/// Os servidores MCP que valem num checkout (I27, I47), e o que ficou de fora.
///
/// São os das settings do Trama e, com as fontes do Claude Code ligadas, os do Claude Code e os
/// dos plugins habilitados, cada nome com a entrada inteira da fonte mais próxima e cada endpoint
/// uma vez.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct McpList {
    /// O `mcp.enabled`: desligado, nenhum servidor conecta.
    pub enabled: bool,
    /// Os servidores, da fonte mais próxima para a mais distante.
    pub servers: Vec<McpServer>,
    /// O que ficou de fora, cada um com o servidor ou o arquivo e o motivo.
    pub problems: Vec<String>,
}

impl McpList {
    /// O servidor com este nome, ou com este nome entre os do mesmo endpoint.
    pub fn named(&self, name: &str) -> Option<&McpServer> {
        self.servers
            .iter()
            .find(|server| server.name == name || server.aliases.iter().any(|alias| alias == name))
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
            disabled: settings
                .each_file(DISABLED_MCPJSON_SERVERS_SETTING)
                .into_iter()
                .filter_map(|(_, _, names)| names.as_array())
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            plugins: PluginSettings::read(settings),
            ..Self::default()
        };
        for name in settings.keys(&format!("{SECTION}.servers")) {
            let path = [SECTION, "servers", name.as_str()];
            if let Some((declaration, scope, file)) = settings.strongest_at(&path) {
                read.declare(&path, declaration, scope, file)?;
            }
        }
        read.servers
            .sort_by_key(|server| matches!(server.origin, McpOrigin::Instance(_)));
        Ok(read)
    }

    /// Acrescenta o servidor da declaração em `path`, que veio de `file`, ou o deixa de fora.
    fn declare(
        &mut self,
        path: &[&str; 3],
        declaration: &Value,
        scope: Option<SettingsScope>,
        file: Option<&Path>,
    ) -> Result<(), SettingsError> {
        let name = path[2];
        match endpoint(name, declaration) {
            Ok(endpoint) => {
                let file = file.map(Path::to_path_buf).unwrap_or_default();
                // Um valor dado na hora conta como das settings da instância.
                let origin = match scope {
                    Some(SettingsScope::Workspace) => McpOrigin::Workspace(file),
                    _ => McpOrigin::Instance(file),
                };
                self.servers.push(McpServer {
                    name: name.to_owned(),
                    endpoint,
                    origin,
                    aliases: Vec::new(),
                });
            }
            Err(McpRefusal::Unsupported(reason)) => {
                self.left_out.push(left_out(name, file, &reason));
            }
            Err(McpRefusal::Invalid(message)) => {
                return Err(SettingsError::invalid(&path.join("."), file, message));
            }
        }
        Ok(())
    }

    /// Os servidores que valem num checkout em `checkout`, ou fora de um, com o HOME em `home`.
    /// Com as fontes do Claude Code ligadas, os arquivos delas e os plugins são lidos agora.
    pub fn resolve(&self, home: Option<&Path>, checkout: Option<&Path>) -> McpList {
        let mut problems = self.left_out.clone();
        let mut catalog = McpCatalog::default();
        for server in &self.servers {
            let endpoint = expanded(&server.origin, server.endpoint.clone());
            catalog.insert(&server.origin, &server.name, endpoint);
        }
        if let Some(plugins) = &self.plugins {
            let homes = home.map(Homes::new);
            let claude = ClaudeSettings::read(homes.as_ref(), checkout);
            let mut disabled = self.disabled.clone();
            disabled.extend(claude.disabled_mcpjson_servers());
            let (sources, unread) = mcp_sources(homes.as_ref(), checkout);
            problems.extend(unread.iter().map(ToString::to_string));
            for source in &sources {
                let project = matches!(source.origin, McpOrigin::ClaudeProject(_));
                let approved = |name: &str| !project || !disabled.iter().any(|off| off == name);
                add(&mut catalog, &mut problems, source, approved);
            }
            for plugin in plugins.plugins(home, checkout, &claude).enabled() {
                let (source, unread) = plugin.mcp_source();
                problems.extend(unread.iter().map(ToString::to_string));
                add(&mut catalog, &mut problems, &source, |_| true);
            }
        }
        McpList {
            enabled: self.enabled,
            servers: distinct(catalog.into_servers(), &mut problems),
            problems,
        }
    }
}

/// Põe no catálogo os servidores aprovados da fonte cujo nome nenhuma fonte mais próxima
/// declarou; os que não valem ficam de fora, com o problema.
fn add(
    catalog: &mut McpCatalog,
    problems: &mut Vec<String>,
    source: &McpSource,
    approved: impl Fn(&str) -> bool,
) {
    for (name, declaration) in &source.servers {
        if catalog.has(name) || !approved(name) {
            continue;
        }
        match endpoint(name, declaration) {
            Ok(endpoint) => {
                catalog.insert(&source.origin, name, expanded(&source.origin, endpoint));
            }
            Err(refusal) => problems.push(left_out(
                name,
                Some(source.origin.file()),
                &refusal.to_string(),
            )),
        }
    }
}

/// O ponto onde um `${NOME}` da declaração de um servidor vira o valor, antes de o endpoint ser
/// comparado com os das outras fontes. A expansão pelo ambiente e pelo cofre fica com o #97, e a
/// fonte diz se um segredo do cofre pode expandir ali (I55); até lá, a declaração passa como está.
const fn expanded(_origin: &McpOrigin, endpoint: McpEndpoint) -> McpEndpoint {
    endpoint
}

/// Os servidores sem dois com o mesmo id de tool depois de saneados, como `a.b` e `a_b`: vale o
/// da fonte mais próxima, e o outro fica de fora, com o problema.
fn distinct(servers: Vec<McpServer>, problems: &mut Vec<String>) -> Vec<McpServer> {
    let mut prefixes = HashSet::new();
    servers
        .into_iter()
        .filter(|server| {
            let fresh = prefixes.insert(trama_mcp::tool_id(&server.name, "tool"));
            if !fresh {
                problems.push(left_out(
                    &server.name,
                    Some(server.origin.file()),
                    "o id das tools dele é o mesmo de outro servidor, cujo nome só difere em \
                     caracteres fora de letras, números, `-` e `_`",
                ));
            }
            fresh
        })
        .collect()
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

/// O endpoint da declaração do servidor `name`, ou por que ela não dá um.
pub fn endpoint(name: &str, declaration: &Value) -> Result<McpEndpoint, McpRefusal> {
    if trama_mcp::tool_id(name, "tool").is_none() {
        return Err(McpRefusal::Invalid(
            "o nome do servidor MCP precisa ter uma letra ou um número ASCII".to_owned(),
        ));
    }
    McpEndpoint::parse(declaration)
}

/// A declaração com que o servidor conecta.
pub fn config(server: &McpServer) -> ServerConfig {
    let transport = match server.endpoint.clone() {
        McpEndpoint::Stdio { command, args, env } => Transport::Stdio { command, args, env },
        McpEndpoint::Http { url, headers } => Transport::Http {
            url,
            headers: headers.into_iter().collect(),
        },
    };
    ServerConfig {
        name: server.name.clone(),
        transport,
    }
}

/// O MCP de um turno: as tools que o modelo vê, os servidores da thread, para o prompt de
/// sistema, e o que ficou de fora.
#[derive(Debug)]
pub struct TurnMcp {
    pub tools: Arc<ToolSet>,
    pub servers: Option<Arc<Servers>>,
    pub problems: Vec<String>,
}

/// Os servidores MCP das threads que o runtime executa.
#[derive(Debug, Default)]
pub struct McpThreads {
    threads: Mutex<HashMap<ThreadId, Arc<Servers>>>,
}

impl McpThreads {
    /// Os servidores da thread com os da lista: os novos começam a conectar, sem esperar.
    /// `None` com o MCP desligado ou sem servidor, e os servidores que a thread tinha caem.
    fn reconcile(
        &self,
        thread: ThreadId,
        list: &McpList,
        timeouts: Timeouts,
        launch: impl FnOnce() -> Launch,
    ) -> Option<Arc<Servers>> {
        let mut threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        if !list.enabled || list.servers.is_empty() {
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
        servers.reconcile(list.servers.iter().map(config).collect(), timeouts);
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
    (list, timeouts): (&McpList, Timeouts),
) -> Option<Arc<Servers>> {
    if let Some(thread) = thread {
        return inner
            .mcp
            .reconcile(thread, list, timeouts, || launch(inner, root));
    }
    if !list.enabled || list.servers.is_empty() {
        return None;
    }
    let servers = Arc::new(Servers::new(launch(inner, root)));
    servers.reconcile(list.servers.iter().map(config).collect(), timeouts);
    Some(servers)
}

/// O MCP do turno: as tools nativas que o modelo vê e, com servidores MCP, as duas do MCP, que
/// leem os servidores da thread, com as fontes do checkout lidas agora.
pub fn turn_tools(
    inner: &Inner,
    thread: ThreadId,
    root: &Path,
    settings: &McpSettings,
    freeform: bool,
) -> TurnMcp {
    let native = inner.tools.for_model(freeform);
    let list = settings.resolve(inner.home.as_deref(), Some(root));
    let servers = inner
        .mcp
        .reconcile(thread, &list, settings.timeouts, || launch(inner, root));
    let tools = match &servers {
        Some(servers) => native.with(tools::mcp_tools(
            Arc::clone(servers),
            inner.instance.thread_files(thread),
        )),
        None => native,
    };
    TurnMcp {
        tools: Arc::new(tools),
        servers,
        problems: list.problems,
    }
}

impl Runtime {
    /// Os servidores MCP que um turno de provider num checkout deste diretório usaria, com a fonte
    /// de cada um e o que ficou de fora, sem conectar nenhum (I44). Num workspace, valem as
    /// settings dele e as fontes do checkout; fora de um, as settings da instância e o escopo de
    /// usuário do Claude Code.
    pub async fn mcp_servers(&self, dir: impl Into<PathBuf>) -> Result<McpList, RuntimeError> {
        let (settings, checkout) = self.checkout_settings(dir).await?;
        let mcp = McpSettings::read(&settings)?;
        Ok(mcp.resolve(self.inner.home.as_deref(), checkout.as_deref()))
    }
}

/// De onde os servidores stdio da thread sobem: a raiz do checkout, com o ambiente do processo
/// sem as credenciais dos providers, como o do terminal, a pasta home do runtime e o
/// `CLAUDE_PROJECT_DIR`, que os servidores do Claude Code recebem.
pub fn launch(inner: &Inner, root: &Path) -> Launch {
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
