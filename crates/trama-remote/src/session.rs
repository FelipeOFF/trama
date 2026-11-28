//! A sessão depois do `initialize`: o checkout remoto, o ambiente dos comandos e o conjunto de
//! redação que o cliente monta na memória (J28, J29).
//!
//! O conjunto tem os `.env*` e o `[env]` do `mise.toml` da raiz e de cada repositório, relidos
//! quando mudam, antes de cada pedido; as variáveis da sessão e do ambiente dos comandos com nome de
//! segredo; os campos de segredo dos arquivos de credencial do home remoto; os valores de
//! `environments.<nome>.env` com o nome da variável; e os padrões de token. Só entram as fontes
//! que o `initialize` ligou, exceto as credenciais de provider, que entram sempre: os valores das
//! variáveis que o `initialize` nomeia como de credencial ficam redigidos mesmo com
//! `redaction.sources.process_env` desligada e nenhum `redaction.allow` as libera. Os valores de
//! `environments.<nome>.env` entram sempre, como variáveis dos comandos: o `env:NOME` do
//! `redaction.allow` os libera, como libera uma variável local.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use trama_core::Redactions;
use trama_core::redaction::{Allowed, Pattern, Rules, Source};
use trama_remote_protocol::{
    CancelParams, Error, GitStatusParams, GitStatusResult, InitializeParams, InitializeResult,
    PROTOCOL_VERSION, RedactionSources, SearchParams, ToolParams, ToolResult, code, method,
};
use trama_tools::sources::{DiskSources, is_secret_name};
use trama_tools::terminal::{self, Shell};
use trama_tools::{CancellationToken, Context, Output};

use crate::environment::{self, lookup};
use crate::file_index::{self, FileIndex};
use crate::rpc::{self, internal, invalid_params};
use crate::{executable, git, search};

/// Os métodos que só valem depois do `initialize`.
pub const METHODS: [&str; 8] = [
    method::GIT_STATUS,
    method::FILES_READ,
    method::FILES_LIST,
    method::FILES_GREP,
    method::FILES_EDIT,
    method::FILES_PATCH,
    method::FILES_SEARCH,
    method::TERMINAL_RUN,
];

/// O checkout remoto, o ambiente dos comandos e a redação de uma sessão.
pub struct Session {
    root: PathBuf,
    dirs: Vec<PathBuf>,
    home: Option<PathBuf>,
    env: Vec<(OsString, OsString)>,
    sources: RedactionSources,
    redactions: Redactions,
    disk: DiskSources,
    /// O índice dos caminhos do checkout, do `files/search`.
    index: Arc<FileIndex>,
}

// O ambiente dos comandos guarda os segredos do login: o Debug mostra só os nomes.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<&OsString> = self.env.iter().map(|(name, _)| name).collect();
        f.debug_struct("Session")
            .field("root", &self.root)
            .field("dirs", &self.dirs)
            .field("env", &env)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// A sessão dos parâmetros do `initialize` e a resposta dele. O erro, que pode citar o que
    /// o Trama mandou, como uma regex que não compila, sai redigido pelo que se sabe antes da
    /// sessão: os valores de `environments.<nome>.env` e os padrões embutidos.
    pub async fn start(params: Value) -> Result<(Self, InitializeResult), Error> {
        let env: Vec<(String, String)> = params
            .get("env")
            .cloned()
            .and_then(|env| serde_json::from_value::<BTreeMap<String, String>>(env).ok())
            .map(|env| env.into_iter().collect())
            .unwrap_or_default();
        let provider_names: Vec<String> = params
            .get("provider_env_vars")
            .cloned()
            .and_then(|names| serde_json::from_value::<Vec<String>>(names).ok())
            .unwrap_or_default();
        Self::opened(params).await.map_err(|error| {
            let redactions = Redactions::new();
            let mut process = env.clone();
            let resolved: Vec<(OsString, OsString)> = env
                .into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect();
            let provider = provider_credentials(&provider_names, &resolved, &mut process);
            redactions.replace_source(Source::Provider, provider);
            redactions.replace_source(Source::Process, process);
            Error::new(error.code, redactions.text(&error.message).into_owned())
        })
    }

    async fn opened(params: Value) -> Result<(Self, InitializeResult), Error> {
        let params: InitializeParams = rpc::params(method::INITIALIZE, params)?;
        if params.protocol_version != PROTOCOL_VERSION {
            return Err(Error::new(
                code::PROTOCOL_MISMATCH,
                format!(
                    "o Trama local fala a versão {} do protocolo, e o cliente remoto {} fala a \
                     versão {PROTOCOL_VERSION}",
                    params.protocol_version,
                    env!("CARGO_PKG_VERSION"),
                ),
            ));
        }
        let rules = rules(&params)?;
        let session_env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let login_timeout = params
            .login_timeout_secs
            .map_or(environment::LOGIN_TIMEOUT, Duration::from_secs);
        let resolved =
            environment::resolve(params.kind, &session_env, &params.env, login_timeout).await;
        let home = lookup(&resolved.vars, "HOME")
            .or_else(|| lookup(&session_env, "HOME"))
            .map(PathBuf::from);
        // Um caminho relativo parte de onde a sessão começa: o home numa sessão SSH.
        let root = std::env::current_dir()
            .map_or_else(|_| params.root.clone(), |dir| dir.join(&params.root));
        let mut dirs = vec![root.clone()];
        dirs.extend(params.repositories.iter().map(|repo| root.join(repo)));
        let redactions = Redactions::new();
        redactions.set_rules(rules);
        redactions.replace_names(Source::Vault, params.redaction.vault_names.clone());
        let mut process: Vec<(String, String)> = params.env.clone().into_iter().collect();
        if params.redaction.sources.process_env {
            process.extend(secret_vars(&session_env));
            process.extend(secret_vars(&resolved.vars));
        }
        let provider =
            provider_credentials(&params.provider_env_vars, &resolved.vars, &mut process);
        redactions.replace_source(Source::Provider, provider);
        redactions.replace_source(Source::Process, process);
        let sha256 = tokio::task::spawn_blocking(executable::sha256)
            .await
            .map_err(|error| internal(error.to_string()))?
            .map_err(|error| internal(format!("o executável do cliente não se leu: {error}")))?;
        let result = InitializeResult {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            sha256,
            environment: resolved.source,
            warning: resolved.warning,
        };
        let root_for_index = root.clone();
        let session = Self {
            root,
            dirs,
            home,
            env: resolved.vars,
            sources: params.redaction.sources,
            redactions,
            disk: DiskSources::default(),
            index: FileIndex::start(
                root_for_index,
                params
                    .file_index_refresh_secs
                    .map_or(file_index::REFRESH, Duration::from_secs),
            ),
        };
        Ok((session, result))
    }

    /// Atende um pedido da sessão. O resultado e o texto do erro saem redigidos.
    pub async fn call(
        self: Arc<Self>,
        method: &str,
        params: Value,
        cancel: CancellationToken,
    ) -> Result<Value, Error> {
        let session = Arc::clone(&self);
        tokio::task::spawn_blocking(move || session.refresh())
            .await
            .map_err(|error| internal(error.to_string()))?;
        let result = Arc::clone(&self).dispatch(method, params, cancel).await;
        match result {
            Ok(value) => Ok(self.redactions.value(value)),
            Err(error) => Err(Error::new(
                error.code,
                self.redactions.text(&error.message).into_owned(),
            )),
        }
    }

    /// O conjunto de redação da sessão, que segue os refreshes dela.
    pub fn redactions(&self) -> Redactions {
        self.redactions.clone()
    }

    /// O texto redigido, como toda resposta sai.
    pub fn redacted(&self, value: Value) -> Value {
        self.redactions.value(value)
    }

    async fn dispatch(
        self: Arc<Self>,
        method: &str,
        params: Value,
        cancel: CancellationToken,
    ) -> Result<Value, Error> {
        match method {
            method::FILES_READ => {
                self.file(method, params, cancel, trama_tools::read_file::run)
                    .await
            }
            method::FILES_LIST => {
                self.file(method, params, cancel, trama_tools::list_directory::run)
                    .await
            }
            method::FILES_GREP => {
                self.file(method, params, cancel, trama_tools::grep::run)
                    .await
            }
            method::FILES_EDIT => {
                self.edit(method, params, cancel, trama_tools::edit_file::run)
                    .await
            }
            method::FILES_PATCH => {
                self.edit(method, params, cancel, trama_tools::apply_patch::run)
                    .await
            }
            method::TERMINAL_RUN => self.terminal(params, cancel).await,
            method::FILES_SEARCH => self.search(params).await,
            method::GIT_STATUS => self.git_status(params).await,
            _ => Err(Error::new(
                code::METHOD_NOT_FOUND,
                format!("o método `{method}` não existe"),
            )),
        }
    }

    /// Relê os arquivos do checkout e do home que mudaram desde o último pedido.
    fn refresh(&self) {
        let checkout = if self.sources.checkout_files {
            self.disk.checkout(&self.dirs)
        } else {
            Vec::new()
        };
        let credentials = match (&self.home, self.sources.credential_files) {
            (Some(home), true) => self.disk.credentials(home),
            _ => Vec::new(),
        };
        self.redactions
            .replace_source_files(Source::Checkout, checkout);
        self.redactions
            .replace_source_files(Source::CredentialFiles, credentials);
    }

    fn context(&self, cancel: CancellationToken) -> Context {
        Context {
            workspace_root: self.root.clone(),
            root: self.root.clone(),
            members: Vec::new(),
            attached: Vec::new(),
            start: None,
            redactions: self.redactions.clone(),
            cancel,
        }
    }

    /// Uma tool de arquivo com o input dos parâmetros, numa thread que pode bloquear.
    async fn file(
        &self,
        method: &str,
        params: Value,
        cancel: CancellationToken,
        run: fn(Value, &Context) -> Output,
    ) -> Result<Value, Error> {
        to_value(&result(self.output(method, params, cancel, run).await?))
    }

    /// Uma tool que grava arquivos: os que ela criou ou removeu entram ou saem do índice da busca.
    async fn edit(
        &self,
        method: &str,
        params: Value,
        cancel: CancellationToken,
        run: fn(Value, &Context) -> Output,
    ) -> Result<Value, Error> {
        let output = self.output(method, params, cancel, run).await?;
        self.index.touched(&output.touched).await;
        to_value(&result(output))
    }

    async fn output(
        &self,
        method: &str,
        params: Value,
        cancel: CancellationToken,
        run: fn(Value, &Context) -> Output,
    ) -> Result<Output, Error> {
        let params: ToolParams = rpc::params(method, params)?;
        let context = self.context(cancel);
        tokio::task::spawn_blocking(move || run(params.input, &context))
            .await
            .map_err(|error| internal(error.to_string()))
    }

    /// O terminal sem sandbox, no ambiente dos comandos.
    async fn terminal(&self, params: Value, cancel: CancellationToken) -> Result<Value, Error> {
        let params: ToolParams = rpc::params(method::TERMINAL_RUN, params)?;
        let shell = Shell {
            home: self.home.clone(),
            env: self.env.clone(),
            max_timeout: None,
        };
        let output = terminal::run(params.input, &self.context(cancel), shell, Ok).await;
        to_value(&result(output))
    }

    async fn search(&self, params: Value) -> Result<Value, Error> {
        let params: SearchParams = rpc::params(method::FILES_SEARCH, params)?;
        let index = self
            .index
            .get()
            .await
            .map_err(|error| internal(format!("o checkout não se leu: {error}")))?;
        to_value(&search::search(&index, &params))
    }

    async fn git_status(&self, params: Value) -> Result<Value, Error> {
        let params: GitStatusParams = rpc::params(method::GIT_STATUS, params)?;
        let mut repositories = Vec::new();
        for path in &params.repositories {
            repositories.push(git::status(&self.root, path, &self.env).await?);
        }
        to_value(&GitStatusResult { repositories })
    }
}

/// O `id` do pedido que a notificação de cancelamento cancela.
pub fn cancelled(params: Value) -> Result<Value, Error> {
    rpc::params::<CancelParams>(method::CANCEL, params).map(|params| params.id)
}

/// As regras da redação dos parâmetros: os padrões embutidos ligados ou não, os da pessoa e o
/// `redaction.allow`.
fn rules(params: &InitializeParams) -> Result<Rules, Error> {
    let redaction = &params.redaction;
    let patterns = redaction
        .patterns
        .iter()
        .map(|pattern| {
            Pattern::new(&pattern.kind, &pattern.regex).map_err(|error| {
                invalid_params(format!("o padrão `{}` não vale: {error}", pattern.kind))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let allowed = redaction
        .allow
        .iter()
        .map(|entry| {
            entry
                .parse::<Allowed>()
                .map_err(|error| invalid_params(error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Rules::new()
        .with_builtin(redaction.sources.patterns)
        .with_patterns(patterns)
        .allowing(allowed))
}

/// As variáveis com nome de segredo, como texto.
fn secret_vars(vars: &[(OsString, OsString)]) -> Vec<(String, String)> {
    vars.iter()
        .filter_map(|(name, value)| Some((name.to_str()?, value.to_str()?)))
        .filter(|(name, _)| is_secret_name(name))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// Os valores das variáveis de credencial de provider, que ficam sempre redigidos: os lidos no
/// ambiente resolvido (a sessão, o de login e os de `environments.<nome>.env` por cima), tirados
/// da fonte do processo para um `redaction.allow` não os liberar.
fn provider_credentials(
    names: &[String],
    resolved: &[(OsString, OsString)],
    process: &mut Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut values = Vec::new();
    for name in names {
        process.retain(|(key, _)| key != name);
        if let Some(value) = lookup(resolved, name).and_then(|value| value.to_str()) {
            values.push((name.clone(), value.trim().to_owned()));
        }
    }
    values
}

fn result(output: Output) -> ToolResult {
    ToolResult {
        content: output.content,
        is_error: output.is_error,
        touched: output.touched,
    }
}

fn to_value(value: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|error| internal(error.to_string()))
}
