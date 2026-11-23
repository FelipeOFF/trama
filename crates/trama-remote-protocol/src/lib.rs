//! O protocolo entre o Trama e o cliente remoto (`trama-remote`, J09): JSON-RPC 2.0, uma mensagem
//! por linha, na entrada e na saída da sessão que o Trama abre com o ambiente. Este crate só tem os
//! tipos, sem I/O: o cliente remoto e o cliente dos ambientes do Trama local usam os mesmos.
//!
//! A sessão começa pelo [`method::INITIALIZE`], que diz a versão do protocolo, o checkout remoto,
//! a redação e as variáveis do ambiente, e acaba no [`method::SHUTDOWN`] ou quando a entrada fecha.
//! As tools de arquivo e o terminal recebem, em [`ToolParams`], o mesmo input que as tools locais
//! do mesmo nome recebem do modelo, e devolvem, em [`ToolResult`], o que elas devolveriam.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A versão do protocolo. O cliente recusa o `initialize` de outra versão.
pub const PROTOCOL_VERSION: u32 = 1;

/// O valor do campo `jsonrpc` de toda mensagem.
pub const JSONRPC: &str = "2.0";

/// Os nomes dos métodos.
pub mod method {
    /// Começa a sessão: [`InitializeParams`](super::InitializeParams) e
    /// [`InitializeResult`](super::InitializeResult).
    pub const INITIALIZE: &str = "initialize";
    /// Encerra o cliente, com os processos que ele abriu, depois de responder `null`.
    pub const SHUTDOWN: &str = "shutdown";
    /// O remote, o HEAD e a branch de cada repositório: [`GitStatusParams`](super::GitStatusParams)
    /// e [`GitStatusResult`](super::GitStatusResult). Não faz fetch.
    pub const GIT_STATUS: &str = "git/status";
    /// O `read_file`.
    pub const FILES_READ: &str = "files/read";
    /// O `list_directory`.
    pub const FILES_LIST: &str = "files/list";
    /// O `grep`.
    pub const FILES_GREP: &str = "files/grep";
    /// O `edit_file`.
    pub const FILES_EDIT: &str = "files/edit";
    /// O `apply_patch`, com o patch como texto no `input`.
    pub const FILES_PATCH: &str = "files/patch";
    /// A busca fuzzy de caminhos: [`SearchParams`](super::SearchParams) e
    /// [`SearchResult`](super::SearchResult).
    pub const FILES_SEARCH: &str = "files/search";
    /// O `terminal`, sem sandbox, com o prazo do `timeout_ms`.
    pub const TERMINAL_RUN: &str = "terminal/run";
    /// A notificação que cancela um pedido em andamento: [`CancelParams`](super::CancelParams).
    /// O pedido cancelado responde como a tool responde a um cancelamento; o terminal devolve a
    /// saída até ali.
    pub const CANCEL: &str = "$/cancelRequest";
}

/// Os códigos de erro do JSON-RPC.
pub mod code {
    /// A linha não é JSON.
    pub const PARSE_ERROR: i64 = -32700;
    /// O JSON não é um pedido JSON-RPC.
    pub const INVALID_REQUEST: i64 = -32600;
    /// O método não existe.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Os parâmetros não são os do método.
    pub const INVALID_PARAMS: i64 = -32602;
    /// O cliente falhou ao atender o pedido.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// A versão do protocolo do `initialize` não é a do cliente.
    pub const PROTOCOL_MISMATCH: i64 = -32001;
    /// Um método antes do `initialize`.
    pub const NOT_INITIALIZED: i64 = -32002;
    /// Um segundo `initialize` na mesma sessão.
    pub const ALREADY_INITIALIZED: i64 = -32003;
}

/// Um pedido ou uma notificação, sem `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// A resposta a um pedido: o `result` ou o `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub jsonrpc: String,
    /// O `id` do pedido, ou `null` quando o pedido não se leu.
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

impl Response {
    /// A resposta com o resultado.
    pub fn result(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC.to_owned(),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// A resposta com o erro.
    pub fn error(id: Value, error: Error) -> Self {
        Self {
            jsonrpc: JSONRPC.to_owned(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Um erro JSON-RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error {
    pub code: i64,
    pub message: String,
}

impl Error {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Onde o ambiente roda: numa máquina por SSH ou num container. Decide o ambiente dos comandos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentKind {
    /// Os comandos rodam com o ambiente de login, lido por `$SHELL -lc env`.
    Ssh,
    /// Os comandos rodam com o ambiente do container, o da sessão.
    Container,
}

/// Os parâmetros do `initialize`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitializeParams {
    /// A versão do protocolo do Trama local, que precisa ser a do cliente.
    pub protocol_version: u32,
    /// A versão do Trama local.
    pub trama_version: String,
    pub kind: EnvironmentKind,
    /// A raiz do checkout remoto: as tools não saem dela.
    pub root: PathBuf,
    /// Os repositórios do checkout, pelo caminho relativo à raiz, cujos `.env*` e `mise.toml` a
    /// redação também lê.
    #[serde(default)]
    pub repositories: Vec<String>,
    #[serde(default)]
    pub redaction: RedactionConfig,
    /// Os valores já resolvidos de `environments.<nome>.env`: entram no ambiente dos comandos e
    /// na redação, com o nome da variável, e ficam só na memória do cliente (J29).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Quantos segundos o shell de login tem para imprimir o ambiente
    /// (`environments.<nome>.login_timeout`); sem ele, 30.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_timeout_secs: Option<u64>,
    /// Por quantos segundos o índice dos caminhos do `files/search` vale antes de ser refeito
    /// (`environments.<nome>.file_index_refresh`); sem ele, 300.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_index_refresh_secs: Option<u64>,
    /// Os nomes das variáveis de credencial de provider (`credential_env_vars()` do Trama local):
    /// os valores delas no ambiente do lado de lá ficam sempre redigidos, sem depender de
    /// `redaction.sources` nem de `redaction.allow`.
    #[serde(default)]
    pub provider_env_vars: Vec<String>,
}

// Os valores de `env` vêm do cofre: o Debug mostra só os nomes, e o que o carrega, como o cliente
// dos ambientes, também deixa de mostrá-los.
impl std::fmt::Debug for InitializeParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<&String> = self.env.keys().collect();
        f.debug_struct("InitializeParams")
            .field("protocol_version", &self.protocol_version)
            .field("trama_version", &self.trama_version)
            .field("kind", &self.kind)
            .field("root", &self.root)
            .field("repositories", &self.repositories)
            .field("redaction", &self.redaction)
            .field("env", &env)
            .field("login_timeout_secs", &self.login_timeout_secs)
            .field("file_index_refresh_secs", &self.file_index_refresh_secs)
            .field("provider_env_vars", &self.provider_env_vars)
            .finish()
    }
}

/// A redação que o Trama local manda: só o que não é segredo, mais os valores de
/// `environments.<nome>.env` (J28).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactionConfig {
    #[serde(default)]
    pub sources: RedactionSources,
    /// O `redaction.patterns`, das duas camadas.
    #[serde(default)]
    pub patterns: Vec<PatternConfig>,
    /// O `redaction.allow`: `env:NOME` e `pattern:<tipo>`.
    #[serde(default)]
    pub allow: Vec<String>,
    /// Os nomes dos segredos do cofre, sem os valores, para o erro de um marcador de um deles
    /// dizer que o valor é do cofre.
    #[serde(default)]
    pub vault_names: Vec<String>,
}

/// O liga e desliga das fontes de `redaction.sources` que o cliente lê do lado de lá.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
// Cada campo é uma chave de liga e desliga de `redaction.sources`, como nas settings.
#[allow(clippy::struct_excessive_bools)]
pub struct RedactionSources {
    /// Os `.env*` e o `[env]` do `mise.toml` do checkout remoto e dos repositórios dele.
    pub checkout_files: bool,
    /// As variáveis da sessão e do ambiente dos comandos com nome de segredo.
    pub process_env: bool,
    /// Os campos de segredo dos arquivos de credencial do home remoto.
    pub credential_files: bool,
    /// Os padrões de token embutidos.
    pub patterns: bool,
}

impl Default for RedactionSources {
    fn default() -> Self {
        Self {
            checkout_files: true,
            process_env: true,
            credential_files: true,
            patterns: true,
        }
    }
}

/// Um padrão de `redaction.patterns`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternConfig {
    #[serde(rename = "type")]
    pub kind: String,
    pub regex: String,
}

/// A resposta do `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitializeResult {
    /// A versão do cliente.
    pub version: String,
    /// O SHA-256 do executável do cliente, em hexadecimal minúsculo.
    pub sha256: String,
    /// De onde vem o ambiente dos comandos.
    pub environment: CommandEnvironment,
    /// Por que o ambiente de login não se leu, quando os comandos caíram no da sessão.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// De onde vem o ambiente dos comandos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandEnvironment {
    /// O ambiente de login, lido por `$SHELL -lc env`.
    Login,
    /// O da sessão, porque o de login não se leu.
    Session,
    /// O do container.
    Container,
}

/// Os parâmetros das tools de arquivo e do terminal: o input da tool local do mesmo nome, como o
/// modelo o mandou.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolParams {
    pub input: Value,
}

/// O que uma tool de arquivo ou o terminal devolve, já redigido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub content: String,
    /// Se a chamada falhou: o conteúdo diz por quê.
    pub is_error: bool,
    /// Os caminhos reais que a chamada leu ou gravou, no ambiente.
    #[serde(default)]
    pub touched: Vec<PathBuf>,
}

/// Os parâmetros do `files/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchParams {
    pub query: String,
    /// Quantos caminhos a busca devolve, no máximo; [`SEARCH_LIMIT`] sem ele.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Quantos caminhos o `files/search` devolve quando o pedido não diz.
pub const SEARCH_LIMIT: usize = 20;

/// A resposta do `files/search`: os caminhos que casam com a consulta, do melhor para o pior, e o
/// que a consulta acha como uma referência `@x`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    pub lookup: Lookup,
}

/// Um caminho, relativo à raiz, e quanto ele casa com a consulta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub path: String,
    pub score: i32,
}

/// O que uma referência `@x` acha no checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Lookup {
    /// O caminho exato, ou o único arquivo cujo caminho termina com ele.
    Found { path: String },
    /// Os melhores dos arquivos cujo caminho termina com ele.
    Ambiguous { paths: Vec<String> },
    /// Nenhum arquivo é ele nem termina com ele.
    Missing,
}

/// Os parâmetros do `git/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatusParams {
    /// Os repositórios, pelo caminho relativo à raiz do checkout; `""` é a raiz.
    pub repositories: Vec<String>,
}

/// A resposta do `git/status`, na ordem do pedido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatusResult {
    pub repositories: Vec<RepositoryStatus>,
}

/// Como está um repositório pedido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryStatus {
    pub path: String,
    /// Se a pasta existe.
    pub exists: bool,
    /// O estado do git, quando a pasta é um repositório git; `None` sem repositório.
    #[serde(default)]
    pub git: Option<GitRepository>,
}

/// O remote, o HEAD e a branch de um repositório git.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRepository {
    /// A URL do `origin`, ou do primeiro remote quando não há `origin`.
    pub remote_url: Option<String>,
    /// O commit do HEAD; `None` num repositório sem commit.
    pub head: Option<String>,
    /// A branch do HEAD; `None` num HEAD destacado.
    pub branch: Option<String>,
}

/// Os parâmetros do [`method::CANCEL`]: o `id` do pedido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelParams {
    pub id: Value,
}

#[cfg(test)]
mod debug_tests {
    use super::{EnvironmentKind, InitializeParams, PROTOCOL_VERSION};

    #[test]
    fn the_debug_of_the_initialize_shows_the_env_names_without_the_values() {
        let params = InitializeParams {
            protocol_version: PROTOCOL_VERSION,
            trama_version: "0.1.0".to_owned(),
            kind: EnvironmentKind::Ssh,
            root: "/srv/app".into(),
            repositories: Vec::new(),
            redaction: super::RedactionConfig::default(),
            env: [("API_TOKEN".to_owned(), "valor-do-cofre-123".to_owned())].into(),
            login_timeout_secs: None,
            file_index_refresh_secs: None,
            provider_env_vars: Vec::new(),
        };

        let shown = format!("{params:?}");

        assert!(shown.contains("API_TOKEN"), "{shown}");
        assert!(!shown.contains("valor-do-cofre-123"), "{shown}");
    }
}
