//! O Trama por cima do Claude Agent (I48, I49, I52, I58, I60 e ADR 0006): o que a sessão da thread
//! leva para o agente valer o conjunto que o Trama calcula, sem nada rodar duas vezes e sem perder
//! os conectores do claude.ai nem o OAuth que o Claude Code guardou.
//!
//! - **MCP:** a trava `strictPluginOnlyCustomization: ["mcp"]` tira do agente os servidores do
//!   `~/.claude.json` e do `.mcp.json`, e o Trama manda no `session/new` os servidores de arquivo
//!   do conjunto dele (`mcp.servers`, `.mcp.json` e `~/.claude.json`), cada um com o nome que o
//!   agente usa para aquele endpoint, para o login guardado valer. Os de plugin e os conectores
//!   ficam com o agente. Os nomes dos arquivos do agente que o Trama não manda são negados na
//!   camada de flag, para nada sobrar se a trava não pegar.
//! - **Managed de administrador:** quando ele faz o Claude Code descartar a trava, o agente lê os
//!   arquivos dele, e o Trama manda só os servidores que ele não carrega daquele jeito. Com um
//!   `managed-mcp.json`, o Claude Code recusa servidores de fora, e o Trama não manda nenhum.
//! - **Hooks:** os das settings do Trama vão na camada de flag, onde o Claude Code deduplica os
//!   iguais aos dos arquivos dele, com os segredos do cofre já nos headers dos hooks `http`, que
//!   o agente não lê; os de plugin ficam com o agente. O `disableAllHooks`, o
//!   `allowedHttpHookUrls` e o `httpHookAllowedEnvVars` do Trama vão junto.
//! - **Plugins:** o `enabledPlugins` leva a escolha do Trama para cada plugin instalado; com as
//!   fontes do Claude Code desligadas, todos ficam desligados.
//! - **Skills:** um plugin local do turno, na pasta da thread, traz as skills do catálogo que o
//!   agente não acha sozinho, as que não estão, pela pasta real, no `~/.claude/skills` nem no
//!   `.claude/skills` do checkout; elas entram como `trama:<skill>`.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use trama_acp::ClaudeOverlay;
use trama_core::ThreadId;
use trama_extensions::mcp::claude_sources;
use trama_extensions::{
    Catalog, ClaudeSettings, Homes, Managed, McpEndpoint, McpOrigin, McpServer, Plugins, Skill,
    SkillSource,
};

use crate::hook_secrets;
use crate::hooks::{
    ALLOWED_HTTP_HOOK_URLS_SETTING, DISABLE_ALL_HOOKS_SETTING, HTTP_HOOK_ALLOWED_ENV_VARS_SETTING,
};
use crate::mcp::{Expansion, McpList, McpSettings};
use crate::plugins::{self, PluginSettings};
use crate::runtime::Inner;
use crate::skills::{self, SkillSettings};
use crate::{RuntimeError, Settings, system_prompt};

/// A pasta do plugin do turno, dentro da pasta dos arquivos da thread.
const PLUGIN_DIR: &str = "claude-plugin";

/// O nome do plugin do turno, que o agente põe na frente das skills dele.
const PLUGIN_NAME: &str = "trama";

/// O que a sessão do Claude Agent recebe do Trama, e o que ficou de fora.
#[derive(Debug, Default)]
pub struct Overlay {
    pub servers: Vec<trama_acp::McpServer>,
    pub claude: ClaudeOverlay,
    /// Os servidores MCP que ficaram de fora, para o aviso do turno.
    pub left_out: Vec<String>,
    /// As settings que não valem, que ficaram de fora da sobreposição.
    pub rejected: Vec<String>,
    /// Os segredos do cofre que ficaram vazios nos headers dos hooks da camada de flag.
    pub withheld: Vec<String>,
}

/// A sobreposição para a sessão da thread, com as settings, os arquivos do Claude Code e as skills
/// lidos agora.
pub async fn prepare(inner: &Inner, thread: ThreadId) -> Result<Overlay, RuntimeError> {
    let place = inner
        .db
        .run(move |db| system_prompt::place(db, thread))
        .await?;
    let settings = inner.live_settings(place.workspace_root.as_deref())?;
    let mut rejected = Vec::new();
    let catalog = match SkillSettings::read(&settings) {
        Ok(read) => {
            let roots = std::iter::once(place.root.clone())
                .chain(place.repositories.iter().cloned())
                .collect();
            Some(skills::load(inner, &read, roots).await?)
        }
        Err(error) => {
            rejected.push(error.to_string());
            None
        }
    };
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
    let (blocks, withheld) = hook_secrets::flag_blocks(inner, &settings, &place.root).await;
    let assembly = Assembly {
        settings,
        servers,
        hooks: flag_hooks(blocks),
        home: inner.home.clone(),
        root: place.root,
        system: inner.system_root.clone(),
        plugin_dir: inner.instance.thread_files(thread).join(PLUGIN_DIR),
        catalog,
    };
    let mut overlay = tokio::task::spawn_blocking(move || assembly.overlay())
        .await
        .map_err(|_| RuntimeError::Stopped)?;
    overlay.rejected.splice(0..0, rejected);
    overlay.withheld = withheld;
    Ok(overlay)
}

/// O que a sobreposição lê, fora do runtime async.
struct Assembly {
    settings: Settings,
    /// Os servidores MCP do conjunto do Trama, com os `${NOME}` expandidos; `None` quando as
    /// settings do MCP não valem.
    servers: Option<McpList>,
    /// Os hooks das settings do Trama para a camada de flag, com os segredos do cofre.
    hooks: Map<String, Value>,
    home: Option<PathBuf>,
    root: PathBuf,
    /// A raiz de onde saem os arquivos de administrador do Claude Code.
    system: PathBuf,
    plugin_dir: PathBuf,
    catalog: Option<Catalog>,
}

impl Assembly {
    fn overlay(self) -> Overlay {
        let homes = self.home.as_deref().map(Homes::new);
        let mut overlay = Overlay::default();
        if let Some(list) = &self.servers {
            self.servers(list, homes.as_ref(), &mut overlay);
        }
        self.hooks(&mut overlay.claude);
        overlay.claude.enabled_plugins = self.plugins(homes.as_ref());
        overlay.claude.plugins = self.turn_plugin(homes.as_ref());
        overlay
    }

    /// Os servidores que vão no `session/new`, a trava e as negações dos nomes que sobram.
    fn servers(&self, list: &McpList, homes: Option<&Homes>, overlay: &mut Overlay) {
        overlay.left_out.clone_from(&list.problems);
        overlay.claude.mcp_lock = true;
        let managed = Managed::read(&self.system, homes);
        let agent = AgentServers::read(homes, &self.root);
        let lock_holds = managed.drops_parent.is_empty();
        let mut kept = HashSet::new();
        let wanted = list
            .servers
            .iter()
            .filter(|server| list.enabled && from_file(&server.origin));
        for server in wanted {
            let name = agent.name_for(server);
            kept.insert(name.to_owned());
            if lock_holds || !agent.loads(name, server) {
                overlay.servers.push(acp_server(name, &server.endpoint));
            }
        }
        if let Some(file) = &managed.mcp_config
            && !overlay.servers.is_empty()
        {
            overlay.left_out.push(format!(
                "os servidores MCP do Trama ficaram fora do Claude Agent: o {} de administrador \
                 faz o Claude Code recusar servidores de quem o embute",
                file.display()
            ));
            overlay.servers.clear();
        }
        let (denied, disabled) = agent.unwanted(&kept);
        overlay.claude.denied_mcp_servers = denied;
        overlay.claude.disabled_mcpjson_servers = disabled;
    }

    /// Os hooks das settings do Trama na camada de flag, com o `disableAllHooks` e as listas dos
    /// hooks `http` dele.
    fn hooks(&self, claude: &mut ClaudeOverlay) {
        claude.disable_all_hooks = self
            .settings
            .get::<bool>(DISABLE_ALL_HOOKS_SETTING)
            .ok()
            .flatten();
        if claude.disable_all_hooks != Some(true) {
            claude.hooks.clone_from(&self.hooks);
        }
        claude.allowed_http_hook_urls = texts(&self.settings, ALLOWED_HTTP_HOOK_URLS_SETTING);
        claude.http_hook_allowed_env_vars =
            texts(&self.settings, HTTP_HOOK_ALLOWED_ENV_VARS_SETTING);
    }

    /// A escolha do Trama para cada plugin que o Claude Code instalou para o checkout.
    fn plugins(&self, homes: Option<&Homes>) -> BTreeMap<String, bool> {
        let Some(homes) = homes else {
            return BTreeMap::new();
        };
        let claude = ClaudeSettings::read(Some(homes), Some(&self.root));
        let on = plugins::claude_code_enabled(&self.settings);
        let plugins = PluginSettings::read(&self.settings).map_or_else(
            || Plugins::read(homes, Some(&self.root), &claude, &[]),
            |read| read.plugins(self.home.as_deref(), Some(&self.root), &claude),
        );
        plugins
            .all()
            .iter()
            .map(|plugin| (plugin.id.clone(), on && plugin.enabled))
            .collect()
    }

    /// O plugin do turno com as skills que o agente não acha sozinho, ou nenhum.
    fn turn_plugin(&self, homes: Option<&Homes>) -> Vec<PathBuf> {
        let found = agent_skill_dirs(homes, &self.root);
        let skills: Vec<(&Skill, PathBuf)> = self
            .catalog
            .iter()
            .flat_map(Catalog::skills)
            .filter(|skill| matches!(skill.source, SkillSource::Personal | SkillSource::Project))
            .filter(|skill| linkable(&skill.name))
            .filter_map(|skill| Some((skill, fs::canonicalize(skill.dir()).ok()?)))
            .filter(|(_, real)| !found.contains(real))
            .collect();
        match write_plugin(&self.plugin_dir, &skills) {
            Ok(true) => vec![self.plugin_dir.clone()],
            Ok(false) => Vec::new(),
            Err(error) => {
                tracing::warn!(%error, dir = %self.plugin_dir.display(), "could not write the Claude Agent turn plugin");
                Vec::new()
            }
        }
    }
}

/// Se o servidor vem de um arquivo, e não de um plugin: os que o Trama manda ao agente.
const fn from_file(origin: &McpOrigin) -> bool {
    !matches!(origin, McpOrigin::Plugin { .. })
}

/// O servidor como ele vai no `session/new`, com o nome que o agente usa.
fn acp_server(name: &str, endpoint: &McpEndpoint) -> trama_acp::McpServer {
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

/// Os servidores que o agente leria sozinho dos arquivos dele, da fonte mais próxima para a mais
/// distante: o escopo local do `~/.claude.json`, o `.mcp.json` do checkout e o escopo de usuário.
struct AgentServers {
    entries: Vec<(String, McpOrigin, Option<McpEndpoint>)>,
}

impl AgentServers {
    fn read(homes: Option<&Homes>, root: &Path) -> Self {
        let (sources, _) = claude_sources(homes, Some(root));
        let entries = sources
            .into_iter()
            .flat_map(|source| {
                let origin = source.origin;
                source.servers.into_iter().map(move |(name, declaration)| {
                    let endpoint = McpEndpoint::parse(&declaration).ok();
                    (name, origin.clone(), endpoint)
                })
            })
            .collect();
        Self { entries }
    }

    /// A entrada que vale para o agente com este nome.
    fn first(&self, name: &str) -> Option<&(String, McpOrigin, Option<McpEndpoint>)> {
        self.entries.iter().find(|(known, ..)| known == name)
    }

    /// O nome que o agente dá ao endpoint do servidor: o do servidor ou um dos outros nomes dele
    /// que o agente usa para o mesmo endpoint; sem nenhum, o do servidor.
    fn name_for<'a>(&self, server: &'a McpServer) -> &'a str {
        let key = server.endpoint.key();
        std::iter::once(&server.name)
            .chain(&server.aliases)
            .find(|name| {
                self.first(name)
                    .and_then(|(_, _, endpoint)| endpoint.as_ref())
                    .is_some_and(|endpoint| endpoint.key() == key)
            })
            .unwrap_or(&server.name)
    }

    /// Se o agente carrega este servidor sozinho, com este nome, da mesma fonte e do mesmo jeito.
    fn loads(&self, name: &str, server: &McpServer) -> bool {
        self.first(name).is_some_and(|(_, origin, endpoint)| {
            *origin == server.origin && endpoint.as_ref() == Some(&server.endpoint)
        })
    }

    /// Os nomes dos arquivos do agente que ficam de fora do conjunto do Trama: os do `.mcp.json`
    /// para o `disabledMcpjsonServers` e os outros para o `deniedMcpServers`.
    fn unwanted(&self, kept: &HashSet<String>) -> (Vec<String>, Vec<String>) {
        let mut denied: Vec<String> = Vec::new();
        let mut disabled: Vec<String> = Vec::new();
        for (name, origin, _) in &self.entries {
            if kept.contains(name) {
                continue;
            }
            let list = match origin {
                McpOrigin::ClaudeProject(_) => &mut disabled,
                _ => &mut denied,
            };
            if !list.contains(name) {
                list.push(name.clone());
            }
        }
        (denied, disabled)
    }
}

/// Os blocos `hooks` das settings do Trama juntados por evento, do arquivo que vale mais para o
/// que vale menos. O schema das settings já recusa um bloco que não vale.
fn flag_hooks(blocks: Vec<Value>) -> Map<String, Value> {
    let mut merged = Map::new();
    let events = blocks
        .into_iter()
        .filter_map(|block| match block {
            Value::Object(events) => Some(events),
            _ => None,
        })
        .flatten();
    for (event, groups) in events {
        let groups = groups.as_array().into_iter().flatten().cloned();
        if let Value::Array(all) = merged
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()))
        {
            all.extend(groups);
        }
    }
    merged
}

/// Os textos da lista `key` de cada arquivo de settings do Trama, somados; `None` sem nenhum.
fn texts(settings: &Settings, key: &str) -> Option<Vec<String>> {
    let files = settings.each_file(key);
    if files.is_empty() {
        return None;
    }
    let mut all: Vec<String> = Vec::new();
    for text in files
        .iter()
        .filter_map(|(_, _, value)| value.as_array())
        .flatten()
        .filter_map(Value::as_str)
    {
        if !all.iter().any(|known| known == text) {
            all.push(text.to_owned());
        }
    }
    Some(all)
}

/// As pastas reais das skills que o agente acha sozinho: as do `~/.claude/skills` e as do
/// `.claude/skills` do checkout.
fn agent_skill_dirs(homes: Option<&Homes>, root: &Path) -> HashSet<PathBuf> {
    homes
        .map(Homes::claude_skills)
        .into_iter()
        .chain(std::iter::once(root.join(".claude").join("skills")))
        .flat_map(|dir| fs::read_dir(dir).into_iter().flatten())
        .filter_map(Result::ok)
        .filter_map(|entry| fs::canonicalize(entry.path()).ok())
        .collect()
}

/// Se o nome da skill serve de nome de pasta no plugin.
fn linkable(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
}

/// Escreve de novo o plugin do turno em `dir`, com um link para a pasta real de cada skill.
/// `false` quando não há skill, e o plugin não fica.
fn write_plugin(dir: &Path, skills: &[(&Skill, PathBuf)]) -> io::Result<bool> {
    match fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if skills.is_empty() {
        return Ok(false);
    }
    let manifest = dir.join(".claude-plugin");
    fs::create_dir_all(&manifest)?;
    let description = "As skills do Trama que o Claude Agent não acha sozinho.";
    fs::write(
        manifest.join("plugin.json"),
        json!({"name": PLUGIN_NAME, "description": description}).to_string(),
    )?;
    let folder = dir.join("skills");
    fs::create_dir_all(&folder)?;
    for (skill, real) in skills {
        std::os::unix::fs::symlink(real, folder.join(&skill.name))?;
    }
    Ok(true)
}
