//! O Trama por cima dos agentes ACP (I48, I49, I52, I61 a I63, ADR 0006): o que a sessão da thread
//! leva para o agente valer o conjunto de hooks e de servidores MCP que o Trama calcula, sem nada
//! conectar duas vezes. O Claude Agent tem a sobreposição dele, em [`crate::claude_overlay`].
//!
//! - **Gemini CLI:** os hooks traduzidos no arquivo de settings de sistema ([`crate::gemini`]) e
//!   os servidores do conjunto que ele não conecta sozinho, pelo nome ou pelo endpoint, lendo as
//!   settings de sistema, as da pessoa e as do workspace dele (I62).
//! - **Antigravity:** só os servidores stdio que ele não conecta sozinho, lendo o `mcp_config`
//!   global e o do workspace (I63). Um servidor http pede o `--process-per-session`; sem ele nos
//!   `args` do agente, fica de fora, com um aviso.
//! - **Outros agentes:** todos os servidores do conjunto, os de plugin inclusive, sem hooks.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Map, Value};
use trama_acp::{ClaudeOverlay, GeminiOverlay};
use trama_core::ThreadId;
use trama_db::SkillInvocation;
use trama_extensions::mcp::MCP_SERVERS;
use trama_extensions::{McpEndpoint, McpServer};

use crate::agents::Kind;
use crate::gemini;
use crate::mcp::{Expansion, McpList, McpSettings};
use crate::runtime::Inner;
use crate::{RuntimeError, Settings, system_prompt};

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
    let place = inner
        .db
        .run(move |db| system_prompt::place(db, thread))
        .await?;
    let settings = inner.live_settings(place.workspace_root.as_deref())?;
    let skills = inner.db.run(move |db| db.skill_invocations(thread)).await?;
    let mut rejected = Vec::new();
    let servers = match McpSettings::read(&settings) {
        Ok(mcp) => {
            let expansion = Expansion::of(inner, Some(&place.root)).await;
            let home = inner.home.as_deref();
            Some(Box::pin(mcp.resolve(&expansion, home, Some(&place.root))).await)
        }
        Err(error) => {
            rejected.push(error.to_string());
            None
        }
    };
    let assembly = Assembly {
        settings,
        servers,
        home: inner.home.clone(),
        root: place.root,
        kind: kind.clone(),
        skills,
    };
    let mut overlay = tokio::task::spawn_blocking(move || assembly.overlay())
        .await
        .map_err(|_| RuntimeError::Stopped)?;
    overlay.rejected = rejected;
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
            Kind::Antigravity { .. } => {
                let mut known = KnownServers::default();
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
            Kind::ClaudeAgent | Kind::Other => KnownServers::default(),
        };
        if let Some(list) = &self.servers {
            self.servers(list, &known, &mut overlay);
        }
        overlay
    }

    /// Os servidores do conjunto que vão no `session/new`: os que o agente não conecta sozinho.
    fn servers(&self, list: &McpList, known: &KnownServers, overlay: &mut Overlay) {
        overlay.left_out.clone_from(&list.problems);
        if !list.enabled {
            return;
        }
        for server in list.servers.iter().filter(|server| !known.has(server)) {
            if let (
                Kind::Antigravity {
                    process_per_session: false,
                },
                McpEndpoint::Http { .. },
            ) = (&self.kind, &server.endpoint)
            {
                overlay.left_out.push(format!(
                    "o servidor MCP `{}` fica fora do Antigravity, que só aceita um servidor http \
                     com o `--process-per-session` nos `args` do agente",
                    server.name
                ));
                continue;
            }
            overlay
                .servers
                .push(acp_server(&server.name, &server.endpoint));
        }
    }
}

/// Os servidores MCP que um agente conecta sozinho, das settings dele: os nomes e os endpoints.
#[derive(Debug, Default)]
pub struct KnownServers {
    names: HashSet<String>,
    endpoints: HashSet<String>,
}

impl KnownServers {
    /// Soma os servidores do `mcpServers` de um arquivo de settings do agente.
    pub fn add(&mut self, file: &Map<String, Value>) {
        let servers = file.get(MCP_SERVERS).and_then(Value::as_object);
        for (name, declaration) in servers.into_iter().flatten() {
            self.names.insert(name.clone());
            if let Some(endpoint) = endpoint(declaration) {
                self.endpoints.insert(endpoint.key());
            }
        }
    }

    /// Se o agente já conecta um servidor com o nome ou com o endpoint deste.
    fn has(&self, server: &McpServer) -> bool {
        self.names.contains(&server.name) || self.endpoints.contains(&server.endpoint.key())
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
