//! Os servidores MCP declarados e as fontes deles (I25, I27 e I47 do grill do M4b).
//!
//! Uma declaração diz o transporte e o endereço do servidor, no formato do `mcpServers` do Claude
//! Code, que o `mcp.servers` das settings do Trama também usa. Um servidor `stdio` sobe o
//! `command` com os `args` e o `env`; um `http` (ou `streamable-http`, o outro nome do Claude Code)
//! fala Streamable HTTP com o `url`, mandando os `headers` em cada request. Sem `type`, o `command`
//! diz que é stdio, e o `url`, que é http. Um servidor SSE, WebSocket ou de outro transporte fica
//! de fora, com um aviso.
//!
//! Os servidores das fontes se somam no [`McpCatalog`], da fonte mais próxima para a mais
//! distante: as settings do Trama, o escopo local do `~/.claude.json`, o `.mcp.json` do checkout,
//! o escopo de usuário do `~/.claude.json` e os plugins habilitados ([`claude_sources`] e
//! [`Plugin::mcp_source`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use trama_hooks::Provenance;

use crate::claude_code::{ClaudeFile, ClaudeFiles};
use crate::{ClaudeProblem, Homes, Plugin, PluginProblem};

/// Os headers de um servidor http, na ordem da declaração: o Claude Code chaveia o login OAuth
/// de um servidor pelo JSON deles nessa ordem. Dois mapas com os mesmos headers em outra ordem
/// são iguais.
pub type Headers = IndexMap<String, String>;

/// Como o Trama fala com um servidor declarado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpEndpoint {
    /// Um processo local que fala MCP pelo stdin e pelo stdout.
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    /// Um servidor remoto que fala Streamable HTTP.
    Http { url: String, headers: Headers },
}

/// Por que uma declaração não dá um servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpRefusal {
    /// A declaração está errada.
    Invalid(String),
    /// A declaração vale, mas o Trama não fala o transporte dela, e o servidor fica de fora.
    Unsupported(String),
}

impl fmt::Display for McpRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Unsupported(message) => formatter.write_str(message),
        }
    }
}

impl McpEndpoint {
    /// O transporte e o endereço da declaração de um servidor.
    pub fn parse(declaration: &Value) -> Result<Self, McpRefusal> {
        let Value::Object(fields) = declaration else {
            return Err(invalid("a declaração do servidor precisa ser um objeto"));
        };
        let kind = match fields.get("type") {
            None | Some(Value::Null) => None,
            Some(Value::String(kind)) => Some(kind.as_str()),
            Some(_) => return Err(invalid("o `type` precisa ser um texto")),
        };
        match kind {
            Some("stdio") => stdio(fields),
            Some("http" | "streamable-http") => http(fields),
            Some("sse") => Err(McpRefusal::Unsupported(
                "o transporte SSE, que o MCP deixou de usar, não é falado pelo Trama; use `http`"
                    .to_owned(),
            )),
            Some("ws") => Err(McpRefusal::Unsupported(
                "o transporte WebSocket não é falado pelo Trama".to_owned(),
            )),
            Some(other) => Err(McpRefusal::Unsupported(format!(
                "o transporte `{other}` não é falado pelo Trama"
            ))),
            None if present(fields, "command") => stdio(fields),
            None if present(fields, "url") => http(fields),
            None => Err(invalid(
                "falta o `command` de um servidor stdio ou o `url` de um servidor http",
            )),
        }
    }

    /// O endpoint que diz se dois servidores são o mesmo (I47): o comando com os `args`, sem o
    /// `env`, ou a URL sem contar a caixa do esquema e do host, a porta padrão e a barra do fim,
    /// como no Claude Code.
    pub fn key(&self) -> String {
        match self {
            Self::Stdio { command, args, .. } => {
                let parts: Vec<&str> = std::iter::once(command.as_str())
                    .chain(args.iter().map(String::as_str))
                    .collect();
                format!("stdio:{}", Value::from(parts))
            }
            Self::Http { url, .. } => format!("url:{}", normalized(url)),
        }
    }
}

/// A URL como o Claude Code a compara; uma que não dá para ler fica como está.
fn normalized(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else {
        return url.to_owned();
    };
    if parsed.query().is_none() && parsed.fragment().is_none() {
        parsed.as_str().trim_end_matches('/').to_owned()
    } else {
        parsed.into()
    }
}

fn stdio(fields: &Map<String, Value>) -> Result<McpEndpoint, McpRefusal> {
    Ok(McpEndpoint::Stdio {
        command: required(fields, "command", "o executável do servidor")?,
        args: strings(fields, "args")?,
        env: texts(fields, "env")?,
    })
}

fn http(fields: &Map<String, Value>) -> Result<McpEndpoint, McpRefusal> {
    Ok(McpEndpoint::Http {
        url: required(fields, "url", "o endereço do servidor")?,
        headers: texts(fields, "headers")?,
    })
}

fn invalid(message: &str) -> McpRefusal {
    McpRefusal::Invalid(message.to_owned())
}

fn present(fields: &Map<String, Value>, key: &str) -> bool {
    fields.get(key).is_some_and(|value| !value.is_null())
}

/// O texto não vazio da chave.
fn required(fields: &Map<String, Value>, key: &str, what: &str) -> Result<String, McpRefusal> {
    match fields.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(McpRefusal::Invalid(format!(
            "o `{key}` precisa dizer {what}"
        ))),
    }
}

/// A lista de textos da chave, vazia sem ela.
fn strings(fields: &Map<String, Value>, key: &str) -> Result<Vec<String>, McpRefusal> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or_else(|| {
                McpRefusal::Invalid(format!("o `{key}` precisa ser uma lista de textos"))
            }),
        Some(_) => Err(McpRefusal::Invalid(format!(
            "o `{key}` precisa ser uma lista de textos"
        ))),
    }
}

/// O mapa de nome para texto da chave, na ordem dela, vazio sem ela; um nome com `null` fica de
/// fora.
fn texts<T: FromIterator<(String, String)>>(
    fields: &Map<String, Value>,
    key: &str,
) -> Result<T, McpRefusal> {
    let refusal = || McpRefusal::Invalid(format!("o `{key}` precisa ser um objeto de textos"));
    match fields.get(key) {
        None | Some(Value::Null) => Ok(std::iter::empty().collect()),
        Some(Value::Object(entries)) => entries
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| {
                value
                    .as_str()
                    .map(|text| (name.clone(), text.to_owned()))
                    .ok_or_else(refusal)
            })
            .collect(),
        Some(_) => Err(refusal()),
    }
}

/// Onde um servidor MCP foi declarado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpOrigin {
    /// O `.trama/settings.json` do workspace.
    Workspace(PathBuf),
    /// O `settings.json` da instância do Trama.
    Instance(PathBuf),
    /// O `projects["<checkout>"].mcpServers` do `~/.claude.json`, o escopo local do Claude Code.
    ClaudeJsonLocal(PathBuf),
    /// O `.mcp.json` da raiz do checkout, o escopo de projeto.
    ClaudeProject(PathBuf),
    /// O `mcpServers` do topo do `~/.claude.json`, o escopo de usuário.
    ClaudeUser(PathBuf),
    /// Um plugin habilitado do Claude Code: o id e a pasta dele.
    Plugin { id: String, root: PathBuf },
}

impl McpOrigin {
    /// O arquivo de onde o servidor veio; num plugin, a pasta dele.
    pub const fn file(&self) -> &PathBuf {
        match self {
            Self::Workspace(file)
            | Self::Instance(file)
            | Self::ClaudeJsonLocal(file)
            | Self::ClaudeProject(file)
            | Self::ClaudeUser(file)
            | Self::Plugin { root: file, .. } => file,
        }
    }

    /// De onde vem a fonte: chegam com o checkout o `.trama/settings.json` do workspace e o
    /// `.mcp.json`. As outras são pessoais: as settings da instância, o `~/.claude.json` e os
    /// plugins que a pessoa instalou.
    pub const fn provenance(&self) -> Provenance {
        match self {
            Self::Workspace(_) | Self::ClaudeProject(_) => Provenance::Checkout,
            Self::Instance(_)
            | Self::ClaudeJsonLocal(_)
            | Self::ClaudeUser(_)
            | Self::Plugin { .. } => Provenance::Personal,
        }
    }

    /// O nome estável da fonte: `workspace`, `instance`, `claude_local`, `claude_project`,
    /// `claude_user` ou `plugin`.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Workspace(_) => "workspace",
            Self::Instance(_) => "instance",
            Self::ClaudeJsonLocal(_) => "claude_local",
            Self::ClaudeProject(_) => "claude_project",
            Self::ClaudeUser(_) => "claude_user",
            Self::Plugin { .. } => "plugin",
        }
    }
}

/// Os servidores de uma fonte, pelo nome, com a declaração como veio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSource {
    pub origin: McpOrigin,
    pub servers: Vec<(String, Value)>,
}

/// Um servidor que vale, com a fonte que venceu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub endpoint: McpEndpoint,
    pub origin: McpOrigin,
    /// Os nomes que fontes mais distantes deram ao mesmo endpoint: o servidor conecta uma vez,
    /// com o nome da fonte mais próxima, e os outros continuam valendo nos matchers dos hooks
    /// (I47).
    pub aliases: Vec<String>,
}

/// Os servidores das fontes, sem repetição (I27 e I47).
///
/// Os servidores entram da fonte mais próxima para a mais distante: um nome que já entrou fica com
/// a entrada inteira da fonte dele, e um endpoint que já entrou com outro nome vira um apelido
/// dele.
#[derive(Debug, Clone, Default)]
pub struct McpCatalog {
    servers: Vec<McpServer>,
    names: BTreeSet<String>,
}

impl McpCatalog {
    /// Se uma fonte mais próxima já declarou o nome.
    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// Põe o servidor `name`, que vem de uma fonte mais distante que as que já entraram. Devolve
    /// `false` quando o nome já é de outra fonte, e o servidor fica de fora.
    pub fn insert(&mut self, origin: &McpOrigin, name: &str, endpoint: McpEndpoint) -> bool {
        if !self.names.insert(name.to_owned()) {
            return false;
        }
        let key = endpoint.key();
        match self
            .servers
            .iter_mut()
            .find(|server| server.endpoint.key() == key)
        {
            Some(known) => known.aliases.push(name.to_owned()),
            None => self.servers.push(McpServer {
                name: name.to_owned(),
                endpoint,
                origin: origin.clone(),
                aliases: Vec::new(),
            }),
        }
        true
    }

    /// Os servidores, na ordem em que entraram.
    pub fn into_servers(self) -> Vec<McpServer> {
        self.servers
    }
}

/// A chave dos servidores, no `~/.claude.json`, no `.mcp.json` e no manifesto de um plugin.
pub const MCP_SERVERS: &str = "mcpServers";

/// O arquivo dos servidores de projeto, na raiz do checkout.
pub const PROJECT_FILE: &str = ".mcp.json";

/// As fontes MCP do Claude Code para um checkout, da mais próxima para a mais distante.
///
/// Como no Claude Code, são o escopo local, que o `~/.claude.json` guarda em
/// `projects["<checkout>"]`, o `.mcp.json` da raiz do checkout e o escopo de usuário, o
/// `mcpServers` do topo do `~/.claude.json`. Do `~/.claude.json` o Trama só lê essas duas chaves. Sem checkout, só o
/// escopo de usuário; sem as pastas pessoais, só o `.mcp.json`. Um arquivo que não existe não tem
/// nenhum servidor, e um que não vale fica de fora, com um problema.
pub fn claude_sources(
    homes: Option<&Homes>,
    checkout: Option<&Path>,
) -> (Vec<McpSource>, Vec<ClaudeProblem>) {
    claude_sources_of(&ClaudeFiles::read(ClaudeFile::mcp(homes, checkout)))
}

/// As fontes MCP do Claude Code entre os arquivos já lidos, na ordem deles. O `~/.claude.json`
/// que não vale fica de fora uma vez, com um problema, nos dois escopos que guarda.
pub fn claude_sources_of(files: &ClaudeFiles) -> (Vec<McpSource>, Vec<ClaudeProblem>) {
    let mut sources = Vec::new();
    let mut problems: Vec<ClaudeProblem> = Vec::new();
    for (file, read) in &files.files {
        let origin = match file {
            ClaudeFile::McpLocal { file, .. } => McpOrigin::ClaudeJsonLocal(file.clone()),
            ClaudeFile::McpProject(file) => McpOrigin::ClaudeProject(file.clone()),
            ClaudeFile::McpUser(file) => McpOrigin::ClaudeUser(file.clone()),
            _ => continue,
        };
        match read {
            Ok(values) => source(&mut sources, &mut problems, origin, values.get(MCP_SERVERS)),
            Err(message) => {
                let problem = ClaudeProblem::File {
                    file: file.file().to_path_buf(),
                    message: message.clone(),
                };
                if !problems.contains(&problem) {
                    problems.push(problem);
                }
            }
        }
    }
    (sources, problems)
}

/// As settings do checkout no `projects` do `~/.claude.json`, pelo caminho como o Trama o vê
/// ou pelo caminho real.
pub(crate) fn local<'a>(
    values: &'a Map<String, Value>,
    checkout: &Path,
) -> Option<&'a Map<String, Value>> {
    let projects = values.get("projects")?.as_object()?;
    let real = std::fs::canonicalize(checkout).ok();
    [Some(checkout.to_path_buf()), real]
        .into_iter()
        .flatten()
        .find_map(|path| projects.get(path.to_str()?)?.as_object())
}

/// A fonte com os servidores do `mcpServers`, quando ele é um objeto.
fn source(
    sources: &mut Vec<McpSource>,
    problems: &mut Vec<ClaudeProblem>,
    origin: McpOrigin,
    servers: Option<&Value>,
) {
    match servers {
        None | Some(Value::Null) => {}
        Some(Value::Object(servers)) => sources.push(McpSource {
            origin,
            servers: servers
                .iter()
                .map(|(name, server)| (name.clone(), server.clone()))
                .collect(),
        }),
        Some(_) => problems.push(ClaudeProblem::McpServers {
            file: origin.file().clone(),
        }),
    }
}

impl Plugin {
    /// Os servidores MCP do plugin como uma fonte, cada um com o nome `plugin:<plugin>:<servidor>`,
    /// como no Claude Code, e o que ficou de fora. O `${CLAUDE_PLUGIN_ROOT}`, o
    /// `${CLAUDE_PLUGIN_DATA}` e o `${user_config.KEY}` das opções não sensíveis são trocados nos
    /// textos da declaração, e um servidor stdio sobe com as variáveis do plugin no ambiente, por
    /// baixo do `env` dele.
    pub fn mcp_source(&self) -> (McpSource, Vec<PluginProblem>) {
        let (servers, problems) = self.mcp_servers();
        let servers = servers
            .into_iter()
            .map(|(name, declaration)| {
                let name = format!("plugin:{}:{name}", self.name);
                (name, self.mcp_declaration(declaration))
            })
            .collect();
        let origin = McpOrigin::Plugin {
            id: self.id.clone(),
            root: self.root.clone(),
        };
        (McpSource { origin, servers }, problems)
    }

    fn mcp_declaration(&self, mut declaration: Value) -> Value {
        expand_texts(&mut declaration, &|text| self.expand(text));
        if let Value::Object(fields) = &mut declaration
            && fields.contains_key("command")
            && let Value::Object(env) = fields
                .entry("env")
                .or_insert_with(|| Value::Object(Map::new()))
        {
            for (name, value) in self.environment() {
                env.entry(name.to_string_lossy())
                    .or_insert_with(|| Value::String(value.to_string_lossy().into_owned()));
            }
        }
        declaration
    }
}

/// Troca cada texto do valor, também dentro de listas e objetos.
fn expand_texts(value: &mut Value, expand: &impl Fn(&str) -> String) {
    match value {
        Value::String(text) => *text = expand(text),
        Value::Array(items) => {
            for item in items {
                expand_texts(item, expand);
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                expand_texts(field, expand);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
