//! O Trama por cima dos agentes ACP (I48, I49, I52, I61 a I63, I66, ADR 0006): o que a sessão da thread
//! leva para o agente valer o conjunto de hooks e de servidores MCP que o Trama calcula, sem nada
//! conectar duas vezes. O Claude Agent tem a sobreposição dele, em [`crate::claude_overlay`].
//!
//! - **Gemini CLI:** os hooks traduzidos no arquivo de settings de sistema ([`crate::gemini`]) e
//!   os servidores do conjunto que ele não conecta sozinho, pelo nome ou pelo endpoint, lendo as
//!   settings de sistema, as da pessoa e as do workspace dele (I62).
//! - **Antigravity:** os servidores stdio e http que ele não conecta sozinho, pelo nome ou pelo
//!   endpoint, lendo o `mcp_config` global e o do workspace (I63, I66). Ele sobe sempre com o
//!   `--process-per-session` ([`crate::agents`]), que faz ele anunciar o transporte http.
//! - **Outros agentes:** todos os servidores do conjunto, os de plugin inclusive, sem hooks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_acp::{ClaudeOverlay, GeminiOverlay};
use trama_core::ThreadId;
use trama_db::SkillInvocation;
use trama_extensions::mcp::{MCP_SERVERS, claude_sources};
use trama_extensions::{Homes, McpEndpoint, McpOrigin, McpServer};

use crate::agents::Kind;
use crate::gemini;
use crate::mcp::{McpList, McpSettings};
use crate::runtime::Inner;
use crate::system_prompt::{self, Place};
use crate::{RuntimeError, Settings};

/// O `mcp_config` global do Antigravity, a partir do HOME, e o do workspace, a partir da raiz do
/// checkout.
const ANTIGRAVITY_GLOBAL: &str = ".gemini/config/mcp_config.json";
const ANTIGRAVITY_WORKSPACE: &str = ".agents/mcp_config.json";

/// Os campos com a URL de um servidor remoto nas settings do Gemini CLI e do Antigravity.
const URL_FIELDS: [&str; 3] = ["httpUrl", "serverUrl", "url"];

/// O que a sessão de um agente ACP recebe do Trama, e o que ficou de fora.
#[derive(Debug, Default)]
pub struct Overlay {
    pub servers: Vec<trama_acp::McpServer>,
    pub claude: ClaudeOverlay,
    pub gemini: GeminiOverlay,
    /// Os servidores MCP que ficaram de fora, para o aviso do turno.
    pub left_out: Vec<String>,
    /// Os hooks que ficaram de fora, para o aviso do turno.
    pub hooks_left_out: Vec<String>,
    /// As settings que não valem, que ficaram de fora da sobreposição.
    pub rejected: Vec<String>,
    /// Os segredos do cofre que ficaram vazios nos headers dos hooks da camada de flag.
    pub withheld: Vec<String>,
}

/// A sobreposição para a sessão da thread num agente declarado, com as settings, os arquivos do
/// agente e as skills invocadas lidos agora.
pub async fn prepare(
    inner: &Inner,
    thread: ThreadId,
    kind: &Kind,
) -> Result<Overlay, RuntimeError> {
    let (place, settings) = thread_settings(inner, thread).await?;
    let skills = inner.db.run(move |db| db.skill_invocations(thread)).await?;
    let mut rejected = Vec::new();
    let servers = trama_servers(inner, &settings, &place.root, &mut rejected).await;
    let assembly = Assembly {
        settings,
        servers,
        home: inner.home.clone(),
        root: place.root,
        kind: kind.clone(),
        skills,
    };
    assemble(move || assembly.overlay(), rejected).await
}

/// O lugar da thread e as settings dele, lidos agora.
pub async fn thread_settings(
    inner: &Inner,
    thread: ThreadId,
) -> Result<(Place, Settings), RuntimeError> {
    let place = inner
        .db
        .run(move |db| system_prompt::place(db, thread))
        .await?;
    let settings = inner.live_settings(place.workspace_root.as_deref())?;
    Ok((place, settings))
}

/// Os servidores MCP do conjunto do Trama num checkout em `root`, com os `${NOME}` expandidos;
/// `None` quando as settings do MCP não valem, com o erro em `rejected`.
pub async fn trama_servers(
    inner: &Inner,
    settings: &Settings,
    root: &Path,
    rejected: &mut Vec<String>,
) -> Option<McpList> {
    match McpSettings::read(settings) {
        Ok(mcp) => Some(mcp.resolve(inner, Some(root)).await),
        Err(error) => {
            rejected.push(error.to_string());
            None
        }
    }
}

/// A sobreposição que `build` monta fora do runtime async, com as settings que ficaram de fora
/// antes de montar na frente das outras.
pub async fn assemble(
    build: impl FnOnce() -> Overlay + Send + 'static,
    rejected: Vec<String>,
) -> Result<Overlay, RuntimeError> {
    let mut overlay = tokio::task::spawn_blocking(build)
        .await
        .map_err(|_| RuntimeError::Stopped)?;
    overlay.rejected.splice(0..0, rejected);
    Ok(overlay)
}

/// O que a sobreposição lê, fora do runtime async.
struct Assembly {
    settings: Settings,
    /// Os servidores MCP do conjunto do Trama, com os `${NOME}` expandidos; `None` quando as
    /// settings do MCP não valem.
    servers: Option<McpList>,
    home: Option<PathBuf>,
    root: PathBuf,
    kind: Kind,
    skills: Vec<SkillInvocation>,
}

impl Assembly {
    fn overlay(self) -> Overlay {
        let mut overlay = Overlay::default();
        let known = match &self.kind {
            Kind::Gemini { system_settings } => {
                let translated = gemini::translate(
                    &self.settings,
                    (self.home.as_deref(), &self.root),
                    system_settings,
                    &self.skills,
                );
                overlay.gemini = translated.overlay;
                overlay.hooks_left_out = translated.left_out;
                translated.servers
            }
            Kind::Antigravity => {
                let mut known = AgentServers::default();
                let global = self
                    .home
                    .as_deref()
                    .map(|home| home.join(ANTIGRAVITY_GLOBAL));
                for file in global
                    .into_iter()
                    .chain([self.root.join(ANTIGRAVITY_WORKSPACE)])
                {
                    known.add(&gemini::object(&file));
                }
                known
            }
            Kind::ClaudeAgent | Kind::Other => AgentServers::default(),
        };
        if let Some(list) = &self.servers {
            servers(list, &known, &mut overlay);
        }
        overlay
    }
}

/// Os servidores do conjunto que vão no `session/new`: os que o agente não conecta sozinho.
fn servers(list: &McpList, known: &AgentServers, overlay: &mut Overlay) {
    overlay.left_out.clone_from(&list.problems);
    if !list.enabled {
        return;
    }
    overlay.servers.extend(
        list.servers
            .iter()
            .filter(|server| !known.has(server))
            .map(|server| acp_server(&server.name, &server.endpoint)),
    );
}

/// Os servidores MCP que um agente conecta sozinho, dos arquivos de settings dele, da fonte mais
/// próxima para a mais distante.
#[derive(Debug, Default)]
pub struct AgentServers {
    entries: Vec<AgentServer>,
}

/// Um servidor dos arquivos do agente: o nome, a fonte, quando ela é um arquivo do Claude Code que
/// o Trama também lê, e o endpoint, quando a declaração dá um.
#[derive(Debug)]
struct AgentServer {
    name: String,
    origin: Option<McpOrigin>,
    endpoint: Option<McpEndpoint>,
}

impl AgentServers {
    /// Os que o Claude Agent leria sozinho dos arquivos dele: o escopo local do `~/.claude.json`,
    /// o `.mcp.json` do checkout e o escopo de usuário.
    pub fn claude(homes: Option<&Homes>, root: &Path) -> Self {
        let (sources, _) = claude_sources(homes, Some(root));
        let entries = sources
            .into_iter()
            .flat_map(|source| {
                let origin = source.origin;
                source
                    .servers
                    .into_iter()
                    .map(move |(name, declaration)| AgentServer {
                        name,
                        origin: Some(origin.clone()),
                        endpoint: McpEndpoint::parse(&declaration).ok(),
                    })
            })
            .collect();
        Self { entries }
    }

    /// Soma os servidores do `mcpServers` de um arquivo de settings do Gemini CLI ou do
    /// Antigravity.
    pub fn add(&mut self, file: &Map<String, Value>) {
        let servers = file.get(MCP_SERVERS).and_then(Value::as_object);
        for (name, declaration) in servers.into_iter().flatten() {
            self.entries.push(AgentServer {
                name: name.clone(),
                origin: None,
                endpoint: endpoint(declaration),
            });
        }
    }

    /// Se o agente já conecta um servidor com o nome ou com o endpoint deste.
    fn has(&self, server: &McpServer) -> bool {
        let key = server.endpoint.key();
        self.entries.iter().any(|known| {
            known.name == server.name
                || known
                    .endpoint
                    .as_ref()
                    .is_some_and(|endpoint| endpoint.key() == key)
        })
    }

    /// A entrada que vale para o agente com este nome.
    fn first(&self, name: &str) -> Option<&AgentServer> {
        self.entries.iter().find(|known| known.name == name)
    }

    /// O nome que o agente dá ao endpoint do servidor: o do servidor ou um dos outros nomes dele
    /// que o agente usa para o mesmo endpoint; sem nenhum, o do servidor.
    pub fn name_for<'a>(&self, server: &'a McpServer) -> &'a str {
        let key = server.endpoint.key();
        std::iter::once(&server.name)
            .chain(&server.aliases)
            .find(|name| {
                self.first(name)
                    .and_then(|known| known.endpoint.as_ref())
                    .is_some_and(|endpoint| endpoint.key() == key)
            })
            .unwrap_or(&server.name)
    }

    /// Se o agente carrega este servidor sozinho, com este nome, da mesma fonte e do mesmo jeito.
    pub fn loads(&self, name: &str, server: &McpServer) -> bool {
        self.first(name).is_some_and(|known| {
            known.origin.as_ref() == Some(&server.origin)
                && known.endpoint.as_ref() == Some(&server.endpoint)
        })
    }

    /// Os nomes dos arquivos do agente que ficam de fora do conjunto do Trama: os do `.mcp.json`
    /// para o `disabledMcpjsonServers` e os outros para o `deniedMcpServers`.
    pub fn unwanted(&self, kept: &HashSet<String>) -> (Vec<String>, Vec<String>) {
        let mut denied: Vec<String> = Vec::new();
        let mut disabled: Vec<String> = Vec::new();
        for known in &self.entries {
            if kept.contains(&known.name) {
                continue;
            }
            let list = match known.origin {
                Some(McpOrigin::ClaudeProject(_)) => &mut disabled,
                _ => &mut denied,
            };
            if !list.contains(&known.name) {
                list.push(known.name.clone());
            }
        }
        (denied, disabled)
    }
}

/// O endpoint de um servidor das settings do agente: um `command`, ou a URL de um remoto, com os
/// nomes de campo do Gemini CLI e do Antigravity.
fn endpoint(declaration: &Value) -> Option<McpEndpoint> {
    let fields = declaration.as_object()?;
    let mut shape = Map::new();
    let copy = |shape: &mut Map<String, Value>, from: &str, to: &str| {
        if let Some(value) = fields.get(from) {
            shape.insert(to.to_owned(), value.clone());
        }
    };
    if fields.contains_key("command") {
        for field in ["command", "args", "env"] {
            copy(&mut shape, field, field);
        }
    } else {
        let url = URL_FIELDS
            .into_iter()
            .find(|field| fields.contains_key(*field))?;
        shape.insert("type".to_owned(), Value::from("http"));
        copy(&mut shape, url, "url");
        copy(&mut shape, "headers", "headers");
    }
    McpEndpoint::parse(&Value::Object(shape)).ok()
}

/// O servidor como ele vai no `session/new`, com o nome que o agente usa.
pub fn acp_server(name: &str, endpoint: &McpEndpoint) -> trama_acp::McpServer {
    let pairs = |map: &mut dyn Iterator<Item = (&String, &String)>| {
        map.map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    };
    match endpoint {
        McpEndpoint::Stdio { command, args, env } => trama_acp::McpServer::Stdio {
            name: name.to_owned(),
            command: command.clone(),
            args: args.clone(),
            env: pairs(&mut env.iter()),
        },
        McpEndpoint::Http { url, headers } => trama_acp::McpServer::Http {
            name: name.to_owned(),
            url: url.clone(),
            headers: pairs(&mut headers.iter()),
        },
    }
}
