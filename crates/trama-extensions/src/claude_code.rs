//! Os arquivos de settings do Claude Code de onde vêm hooks e plugins (I05 e I15 do grill do M4b).
//!
//! São o `~/.claude/settings.json` da pessoa e o `.claude/settings.json` e o
//! `.claude/settings.local.json` do checkout.
//! Desses arquivos o Trama só lê o `hooks`, o `disableAllHooks`, o `allowedHttpHookUrls`, o
//! `httpHookAllowedEnvVars`, o `enabledPlugins`, o `disabledMcpjsonServers` e, no do usuário, o
//! `pluginConfigs`. O resto deles é do Claude Code e não passa pelo schema das settings do Trama.
//!
//! [`ClaudeFile`] diz a parte de cada arquivo do Claude Code que o Trama lê, também dos que trazem
//! servidores MCP ([`crate::mcp::claude_sources`]), para quem guarda a versão de cada um perceber
//! só a mudança que o Trama vê (I42 do grill do M4b).

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_hooks::HttpPolicy;

use crate::{Homes, HookCatalog, HookOrigin, HookProblem};

/// A chave dos hooks, no Claude Code e no Trama.
pub const HOOKS: &str = "hooks";

/// A chave que desliga todos os hooks, no Claude Code e no Trama.
pub const DISABLE_ALL_HOOKS: &str = "disableAllHooks";

/// A chave das URLs que os hooks `http` podem chamar, no Claude Code e no Trama.
pub const ALLOWED_HTTP_HOOK_URLS: &str = "allowedHttpHookUrls";

/// A chave das variáveis que os headers dos hooks `http` podem expandir, no Claude Code e no
/// Trama.
pub const HTTP_HOOK_ALLOWED_ENV_VARS: &str = "httpHookAllowedEnvVars";

/// A chave que liga e desliga cada plugin pelo id, no Claude Code e no Trama.
pub const ENABLED_PLUGINS: &str = "enabledPlugins";

/// A chave que tira servidores do `.mcp.json` pelo nome, no Claude Code e no Trama (I28).
pub const DISABLED_MCPJSON_SERVERS: &str = "disabledMcpjsonServers";

/// A chave das opções que a pessoa deu a cada plugin, no `~/.claude/settings.json`.
pub const PLUGIN_CONFIGS: &str = "pluginConfigs";

/// Os arquivos de settings do Claude Code de um checkout que existem e valem, do que vale mais
/// para o que vale menos, como no Claude Code: o local, o do projeto e o do usuário.
#[derive(Debug, Clone, Default)]
pub struct ClaudeSettings {
    files: Vec<(HookOrigin, Map<String, Value>)>,
    problems: Vec<ClaudeProblem>,
}

/// Uma parte de um arquivo do Claude Code que o Trama deixou de fora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeProblem {
    /// O arquivo não pôde ser lido ou não é um objeto JSON.
    File { file: PathBuf, message: String },
    /// O `disableAllHooks` do arquivo não é `true` nem `false`.
    DisableAllHooks { file: PathBuf },
    /// O `mcpServers` do arquivo não é um objeto.
    McpServers { file: PathBuf },
    /// Uma lista dos hooks `http` do arquivo (`key`) não é uma lista de textos e conta como uma
    /// lista vazia, para um erro de digitação não abrir o que a pessoa quis fechar.
    HttpList { file: PathBuf, key: &'static str },
}

impl fmt::Display for ClaudeProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { file, message } => write!(
                formatter,
                "o arquivo do Claude Code {} não vale e fica de fora: {message}",
                file.display()
            ),
            Self::DisableAllHooks { file } => write!(
                formatter,
                "o `{DISABLE_ALL_HOOKS}` em {} não vale e fica de fora: precisa ser true ou false",
                file.display()
            ),
            Self::McpServers { file } => write!(
                formatter,
                "o `mcpServers` em {} não vale e fica de fora: precisa ser um objeto",
                file.display()
            ),
            Self::HttpList { file, key } => write!(
                formatter,
                "o `{key}` em {} não vale: precisa ser uma lista de textos, e conta como uma \
                 lista vazia",
                file.display()
            ),
        }
    }
}

/// Um arquivo do Claude Code de onde o Trama lê hooks, plugins ou servidores MCP, com a parte dele
/// que o Trama lê.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ClaudeFile {
    /// O `.claude/settings.local.json` do checkout.
    Local(PathBuf),
    /// O `.claude/settings.json` do checkout.
    Project(PathBuf),
    /// O `~/.claude/settings.json`.
    User(PathBuf),
    /// O `projects["<checkout>"].mcpServers` do `~/.claude.json`, o escopo local do MCP.
    McpLocal { file: PathBuf, checkout: PathBuf },
    /// O `.mcp.json` da raiz do checkout, o escopo de projeto do MCP.
    McpProject(PathBuf),
    /// O `mcpServers` do topo do `~/.claude.json`, o escopo de usuário do MCP.
    McpUser(PathBuf),
}

/// As pastas de onde vêm os arquivos do Claude Code de um checkout: o próprio checkout ou, na raiz
/// de um workspace virtual, cada membro, pelo apelido.
pub fn checkouts(checkout: &Path) -> Vec<PathBuf> {
    members(checkout).map_or_else(
        || vec![checkout.to_path_buf()],
        |members| members.into_iter().map(|(_, root)| root).collect(),
    )
}

/// O arquivo em que o runtime deixa, na raiz de um workspace virtual, os membros que ele aceitou,
/// pelo apelido. Só a raiz de um workspace virtual tem esse arquivo.
pub const MEMBERS_FILE: &str = ".trama/members.json";

/// Os membros, apelido e pasta, quando `root` é a raiz de um workspace virtual; `None` num
/// checkout comum.
///
/// A lista vem do runtime: os membros que ele aceitou, gravados por [`write_members`] na raiz a
/// cada sincronização, e não do nome da pasta nem dos links dela.
pub fn members(root: &Path) -> Option<Vec<(String, PathBuf)>> {
    let text = std::fs::read_to_string(root.join(MEMBERS_FILE)).ok()?;
    let listed: serde_json::Map<String, Value> = serde_json::from_str(&text).ok()?;
    Some(
        listed
            .into_iter()
            .filter_map(|(alias, path)| Some((alias, PathBuf::from(path.as_str()?))))
            .collect(),
    )
}

/// Grava na raiz de um workspace virtual os membros aceitos, pelo apelido, para [`members`].
pub fn write_members(root: &Path, members: &[(String, PathBuf)]) -> std::io::Result<()> {
    let listed: serde_json::Map<String, Value> = members
        .iter()
        .map(|(alias, path)| (alias.clone(), Value::String(path.display().to_string())))
        .collect();
    let file = root.join(MEMBERS_FILE);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(listed)).map_err(std::io::Error::other)?;
    std::fs::write(file, bytes)
}

/// As chaves que o Trama lê dos arquivos de settings do Claude Code; o do usuário também tem o
/// [`PLUGIN_CONFIGS`].
const READ_KEYS: [&str; 6] = [
    HOOKS,
    DISABLE_ALL_HOOKS,
    ALLOWED_HTTP_HOOK_URLS,
    HTTP_HOOK_ALLOWED_ENV_VARS,
    ENABLED_PLUGINS,
    DISABLED_MCPJSON_SERVERS,
];

impl ClaudeFile {
    /// Os arquivos de settings do checkout em `checkout`, quando há um, e, com as pastas pessoais,
    /// o do usuário, do que vale mais para o que vale menos, como no Claude Code.
    ///
    /// Na raiz de um workspace virtual, os arquivos de cada membro, pelo apelido (K38).
    pub fn settings(homes: Option<&Homes>, checkout: Option<&Path>) -> Vec<Self> {
        let mut files = Vec::new();
        for checkout in checkout.map(checkouts).unwrap_or_default() {
            let project = checkout.join(".claude");
            files.push(Self::Local(project.join("settings.local.json")));
            files.push(Self::Project(project.join("settings.json")));
        }
        files.extend(homes.map(|homes| Self::User(homes.claude_settings())));
        files
    }

    /// As fontes MCP do checkout, da mais próxima para a mais distante: o escopo local, o
    /// `.mcp.json` e o escopo de usuário. Sem checkout, só o escopo de usuário; sem as pastas
    /// pessoais, só o `.mcp.json`.
    ///
    /// Na raiz de um workspace virtual, as fontes de cada membro, pelo apelido (K38).
    pub fn mcp(homes: Option<&Homes>, checkout: Option<&Path>) -> Vec<Self> {
        let json = homes.map(Homes::claude_json);
        let checkouts = checkout.map(checkouts).unwrap_or_default();
        let local = json.iter().flat_map(|file| {
            checkouts.iter().map(|checkout| Self::McpLocal {
                file: file.clone(),
                checkout: checkout.clone(),
            })
        });
        let project = checkouts
            .iter()
            .map(|checkout| Self::McpProject(checkout.join(crate::mcp::PROJECT_FILE)));
        local
            .chain(project)
            .chain(json.clone().map(Self::McpUser))
            .collect()
    }

    /// Os arquivos de settings e depois as fontes MCP.
    pub fn all(homes: Option<&Homes>, checkout: Option<&Path>) -> Vec<Self> {
        let mut files = Self::settings(homes, checkout);
        files.extend(Self::mcp(homes, checkout));
        files
    }

    /// O caminho do arquivo.
    pub fn file(&self) -> &Path {
        match self {
            Self::Local(file)
            | Self::Project(file)
            | Self::User(file)
            | Self::McpLocal { file, .. }
            | Self::McpProject(file)
            | Self::McpUser(file) => file,
        }
    }

    /// O que o Trama lê do que a leitura achou no arquivo: só as chaves dele, nenhuma num
    /// arquivo que não existe, ou por que o arquivo não vale.
    pub fn load(&self, read: io::Result<Vec<u8>>) -> ClaudeRead {
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => return Err(format!("não foi possível ler: {error}")),
        };
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| format!("não foi possível ler: {error}"))?;
        parse(text).map(|values| self.view(values))
    }

    /// A parte das settings do arquivo que o Trama lê.
    fn view(&self, mut values: Map<String, Value>) -> Map<String, Value> {
        let keep = |values: &mut Map<String, Value>, keys: &[&str]| {
            values.retain(|key, _| keys.contains(&key.as_str()));
        };
        match self {
            Self::Local(_) | Self::Project(_) => keep(&mut values, &READ_KEYS),
            Self::User(_) => keep(&mut values, &[&READ_KEYS[..], &[PLUGIN_CONFIGS]].concat()),
            Self::McpProject(_) | Self::McpUser(_) => keep(&mut values, &[crate::mcp::MCP_SERVERS]),
            Self::McpLocal { checkout, .. } => {
                values = crate::mcp::local(&values, checkout)
                    .and_then(|project| project.get(crate::mcp::MCP_SERVERS))
                    .map(|servers| {
                        Map::from_iter([(crate::mcp::MCP_SERVERS.to_owned(), servers.clone())])
                    })
                    .unwrap_or_default();
            }
        }
        values
    }
}

/// A parte que o Trama lê de um arquivo do Claude Code, vazia num arquivo que não existe, ou por
/// que ele não vale.
pub type ClaudeRead = Result<Map<String, Value>, String>;

/// Os arquivos do Claude Code de um checkout como uma leitura os achou.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeFiles {
    pub files: Vec<(ClaudeFile, ClaudeRead)>,
}

impl ClaudeFiles {
    /// Lê agora os arquivos.
    pub fn read(files: Vec<ClaudeFile>) -> Self {
        let files = files
            .into_iter()
            .map(|file| {
                let read = file.load(std::fs::read(file.file()));
                (file, read)
            })
            .collect();
        Self { files }
    }
}

impl ClaudeSettings {
    /// Os arquivos do Claude Code do checkout em `checkout`, quando há um, e, com as pastas
    /// pessoais, o do usuário, lidos agora. Um arquivo que não existe não tem nada; um que não pôde
    /// ser lido ou não é um objeto JSON fica de fora, com um problema.
    pub fn read(homes: Option<&Homes>, checkout: Option<&Path>) -> Self {
        Self::of(&ClaudeFiles::read(ClaudeFile::settings(homes, checkout)))
    }

    /// Os arquivos de settings do Claude Code entre os já lidos.
    pub fn of(files: &ClaudeFiles) -> Self {
        let mut settings = Self::default();
        for (file, read) in &files.files {
            let origin = match file {
                ClaudeFile::Local(file) => HookOrigin::ClaudeLocal(file.clone()),
                ClaudeFile::Project(file) => HookOrigin::ClaudeProject(file.clone()),
                ClaudeFile::User(file) => HookOrigin::ClaudeUser(file.clone()),
                _ => continue,
            };
            match read {
                Ok(values) => {
                    let mut values = values.clone();
                    settings.problems.extend(repair(&mut values, file.file()));
                    settings.files.push((origin, values));
                }
                Err(message) => settings.problems.push(ClaudeProblem::File {
                    file: file.file().to_path_buf(),
                    message: message.clone(),
                }),
            }
        }
        settings
    }

    /// O `disableAllHooks` do arquivo que vale mais entre os que o definem, com o arquivo.
    pub fn disable_all_hooks(&self) -> Option<(bool, &Path)> {
        self.files.iter().find_map(|(origin, values)| {
            values
                .get(DISABLE_ALL_HOOKS)
                .and_then(Value::as_bool)
                .map(|disabled| (disabled, origin.file().as_path()))
        })
    }

    /// O que os arquivos deixam os hooks `http` fazer: as listas de cada um que as define, somadas.
    pub fn http_policy(&self) -> HttpPolicy {
        let mut policy = HttpPolicy::default();
        for (_, values) in &self.files {
            if let Some(urls) = values.get(ALLOWED_HTTP_HOOK_URLS).and_then(texts) {
                policy.allow_urls(urls);
            }
            if let Some(names) = values.get(HTTP_HOOK_ALLOWED_ENV_VARS).and_then(texts) {
                policy.allow_env_vars(names);
            }
        }
        policy
    }

    /// Soma ao catálogo os hooks de cada arquivo, do que vale mais para o que vale menos, e
    /// devolve os problemas do que ficou de fora.
    pub fn add_hooks(&self, catalog: &mut HookCatalog) -> Vec<HookProblem> {
        self.files
            .iter()
            .filter_map(|(origin, values)| {
                values
                    .get(HOOKS)
                    .filter(|hooks| !hooks.is_null())
                    .map(|hooks| catalog.add(origin, hooks))
            })
            .flatten()
            .collect()
    }

    /// O `enabledPlugins` de cada arquivo que o define, do que vale menos para o que vale mais,
    /// com o arquivo.
    pub fn enabled_plugins(&self) -> Vec<(&Path, &Value)> {
        self.files
            .iter()
            .rev()
            .filter_map(|(origin, values)| {
                values
                    .get(ENABLED_PLUGINS)
                    .map(|enabled| (origin.file().as_path(), enabled))
            })
            .collect()
    }

    /// Os nomes do `disabledMcpjsonServers` de todos os arquivos: a recusa de um servidor do
    /// `.mcp.json` vale venha de que arquivo vier, como no Claude Code.
    pub fn disabled_mcpjson_servers(&self) -> Vec<String> {
        self.files
            .iter()
            .filter_map(|(_, values)| values.get(DISABLED_MCPJSON_SERVERS)?.as_array())
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    /// As opções que a pessoa deu ao plugin `id`, que o Claude Code guarda em
    /// `pluginConfigs.<id>.options` do `~/.claude/settings.json`.
    pub fn plugin_options(&self, id: &str) -> Option<&Map<String, Value>> {
        let (_, values) = self
            .files
            .iter()
            .find(|(origin, _)| matches!(origin, HookOrigin::ClaudeUser(_)))?;
        values
            .get(PLUGIN_CONFIGS)?
            .get(id)?
            .get("options")?
            .as_object()
    }

    /// O que ficou de fora dos arquivos.
    pub fn problems(&self) -> &[ClaudeProblem] {
        &self.problems
    }
}

/// Troca o que não vale nas chaves que o Trama lê de um arquivo e devolve os problemas: um
/// `disableAllHooks` que não é `true` nem `false` sai, e uma lista dos hooks `http` que não é uma
/// lista de textos vira uma lista vazia.
fn repair(values: &mut Map<String, Value>, file: &Path) -> Vec<ClaudeProblem> {
    let mut problems = Vec::new();
    if values
        .get(DISABLE_ALL_HOOKS)
        .is_some_and(|value| !value.is_boolean() && !value.is_null())
    {
        values.remove(DISABLE_ALL_HOOKS);
        let file = file.to_path_buf();
        problems.push(ClaudeProblem::DisableAllHooks { file });
    }
    for key in [ALLOWED_HTTP_HOOK_URLS, HTTP_HOOK_ALLOWED_ENV_VARS] {
        if values
            .get(key)
            .is_some_and(|value| !value.is_null() && texts(value).is_none())
        {
            values.insert(key.to_owned(), Value::Array(Vec::new()));
            let file = file.to_path_buf();
            problems.push(ClaudeProblem::HttpList { file, key });
        }
    }
    problems
}

/// Os textos de uma lista de textos; `None` num `null` ou em outro valor.
fn texts(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// O objeto JSON de um arquivo, `None` quando ele não existe, ou por que ele não vale.
pub(crate) fn read(file: &Path) -> Result<Option<Map<String, Value>>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("não foi possível ler: {error}")),
    };
    parse(&text).map(Some)
}

/// O objeto JSON do texto, ou por que ele não vale.
fn parse(text: &str) -> Result<Map<String, Value>, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(values)) => Ok(values),
        Ok(_) => Err("o arquivo precisa ser um objeto JSON".to_owned()),
        Err(error) => Err(format!("não é um JSON válido: {error}")),
    }
}

#[cfg(test)]
#[path = "claude_code_tests.rs"]
mod tests;
