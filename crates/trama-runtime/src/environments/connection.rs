//! A conexão com os ambientes remotos (J06, J07, J09, J10, J12, J31, R08, R11, R12): o transporte
//! do cliente dos ambientes com o que o runtime sabe de cada um, a chave do host aceita no banco,
//! a credencial guardada, o `trama-remote` da plataforma do ambiente e a sessão com ele, uma por
//! processo e ambiente.
//!
//! O `known_hosts` da instância é gerado das chaves aceitas antes de cada conexão, e o
//! `initialize` leva ao cliente só o que não é segredo da redação e os valores de
//! `environments.<nome>.env` (J28, J29).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Mutex;
use trama_environments::{
    Auth, Client, HostKey, Platform, SshTiming, Target, Transport, TransportSettings,
    write_known_hosts,
};
use trama_llm::credentials::credential_env_vars;
use trama_remote_protocol::{EnvironmentKind as RemoteKind, InitializeParams, PROTOCOL_VERSION};

use super::{Environment, EnvironmentName, EnvironmentSecret, Location, environments};
use crate::instance::HOME_VAR;
use crate::{Instance, Runtime, RuntimeError, Settings};

/// A pasta da instância com os sockets das conexões mestras e o `known_hosts` dos ambientes.
pub const STATE_DIR: &str = "ssh";

/// A variável que faz o `trama` servir de askpass da senha do ambiente que ela nomeia (J07).
pub const ASKPASS_VAR: &str = "TRAMA_ASKPASS_ENVIRONMENT";

/// A versão do `trama-remote` que o Trama envia: a do Trama local (J09).
pub const REMOTE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// O que o runtime guarda dos ambientes no processo: onde achar os programas, o askpass e os
/// binários, e a sessão aberta com cada ambiente.
pub struct Remotes {
    askpass: PathBuf,
    binaries: PathBuf,
    path: Option<OsString>,
    /// O executável do `trama-env` e o arquivo da chave das credenciais que ele recebe.
    server: PathBuf,
    key_file: Option<String>,
    pub(super) open: Mutex<HashMap<String, Arc<Connection>>>,
}

impl Remotes {
    /// O askpass é o executável do processo, o `trama`, que serve a senha guardada; os binários
    /// ficam em `binaries` ou na pasta dele.
    pub fn new(binaries: Option<PathBuf>, path: Option<String>) -> Self {
        // Sem o executável, o askpass, o `trama-env` e os binários ficam sem caminho, e a falha
        // apareceria longe da causa: o aviso a diz.
        let exe = std::env::current_exe().unwrap_or_else(|error| {
            tracing::warn!(%error, "the trama executable path is unknown; environments will fail");
            PathBuf::new()
        });
        Self {
            askpass: exe.clone(),
            server: exe.clone(),
            key_file: None,
            binaries: binaries
                .unwrap_or_else(|| exe.parent().map(Path::to_path_buf).unwrap_or_default()),
            path: path.map(OsString::from),
            open: Mutex::default(),
        }
    }
}

impl Remotes {
    /// Os mesmos, com o `trama-env` servido por `server` (o executável do processo, sem ele) e com
    /// o arquivo da chave das credenciais do processo, que o servidor recebe para ler o cofre.
    #[must_use]
    pub fn with_server(mut self, server: Option<PathBuf>, key_file: Option<String>) -> Self {
        if let Some(server) = server {
            self.server = server;
        }
        self.key_file = key_file.filter(|path| !path.trim().is_empty());
        self
    }

    /// O servidor MCP `trama-env` da thread (J37): o executável em caminho absoluto, o subcomando
    /// escondido e a thread nos argumentos, e no ambiente a instância, o `PATH` dos programas dos
    /// ambientes e o arquivo da chave, quando o processo usa um.
    pub fn server(
        &self,
        instance: &Instance,
        thread: trama_core::ThreadId,
    ) -> trama_acp::McpServer {
        let mut env = vec![(HOME_VAR.to_owned(), instance.dir().display().to_string())];
        if let Some(path) = &self.path {
            env.push(("PATH".to_owned(), path.to_string_lossy().into_owned()));
        }
        if let Some(key_file) = &self.key_file {
            env.push((
                crate::credentials::KEY_FILE_VAR.to_owned(),
                key_file.clone(),
            ));
        }
        trama_acp::McpServer::Stdio {
            name: super::SERVER_NAME.to_owned(),
            command: self.server.display().to_string(),
            args: vec![super::SERVER_SUBCOMMAND.to_owned(), thread.to_string()],
            env,
        }
    }
}

impl std::fmt::Debug for Remotes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // O `PATH` vem do ambiente do processo, que fica fora do Debug.
        f.debug_struct("Remotes")
            .field("askpass", &self.askpass)
            .field("binaries", &self.binaries)
            .finish_non_exhaustive()
    }
}

/// A conexão de um processo com um ambiente: o cliente dos ambientes, com o transporte, o
/// `trama-remote` instalado e a sessão com ele, já com o `initialize`, que se refaz quando cai.
pub type Connection = Client;

/// A chave que o host de um ambiente SSH mostra, comparada com a aceita.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostKeyCheck {
    pub key: HostKey,
    pub accepted: Acceptance,
    /// Se a chave já está no `~/.ssh/known_hosts` da pessoa.
    pub in_known_hosts: bool,
}

/// O que o banco tem da chave do host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acceptance {
    /// Nenhuma chave aceita.
    None,
    /// A chave mostrada é a aceita.
    Same,
    /// A aceita é outra.
    Different,
}

/// O que o `trama env test` viu depois de conectar.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tested {
    /// A versão do `trama-remote` que respondeu.
    pub version: String,
    pub platform: Platform,
    /// Se o binário foi enviado agora.
    pub uploaded: bool,
    /// Os avisos: o ambiente de login que caiu no da sessão e, no checkout de um workspace, a
    /// divergência de branch ou de commit e o repositório que falta do lado de lá, como os do
    /// `trama run`.
    pub warnings: Vec<String>,
}

/// A senha guardada do ambiente, que o `trama` serve como askpass ao `ssh` da conexão mestra
/// (J07), lida das credenciais cifradas da instância com a chave do processo.
pub fn stored_password(instance: &Instance, name: &str) -> Result<String, RuntimeError> {
    let credentials = trama_llm::credentials::EnvironmentCredentials::new(
        instance.dir(),
        crate::credentials::process_keys(),
    );
    let stored = credentials
        .all()
        .map_err(|error| RuntimeError::Environments(error.to_string()))?
        .remove(name);
    match stored {
        Some(EnvironmentSecret::Password { password }) => Ok(password),
        _ => Err(RuntimeError::Environments(format!(
            "o ambiente `{name}` não tem senha guardada; guarde-a com `trama auth login env:{name}`"
        ))),
    }
}

impl Runtime {
    /// A chave que o host do ambiente SSH mostra numa conexão sem autenticação, comparada com a
    /// aceita e com o `~/.ssh/known_hosts` da pessoa. Nada é aceito aqui.
    pub async fn scan_host_key(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<HostKeyCheck, RuntimeError> {
        let (_, environment) = self.declared_environment(dir, name).await?;
        let transport = self.transport(&environment, Auth::Default)?;
        let key = transport.scan_host_key().await?;
        let accepted = match environment.host_key.as_deref().and_then(HostKey::from_line) {
            None => Acceptance::None,
            Some(accepted) if accepted == key => Acceptance::Same,
            Some(_) => Acceptance::Different,
        };
        let in_known_hosts = self
            .inner
            .home
            .as_ref()
            .is_some_and(|home| key.is_in(&home.join(".ssh").join("known_hosts")));
        Ok(HostKeyCheck {
            key,
            accepted,
            in_known_hosts,
        })
    }

    /// Grava a chave do host que a pessoa aceitou para o ambiente, no lugar da que havia, e fecha
    /// a conexão aberta com a chave anterior.
    pub async fn accept_host_key(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
        key: &HostKey,
    ) -> Result<(), RuntimeError> {
        let dir = dir.into();
        let line = key.line(name.as_str());
        let owned = name.to_string();
        self.inner
            .db
            .run(move |db| db.accept_host_key(&owned, &line))
            .await?;
        self.disconnect_environment(dir, name).await?;
        Ok(())
    }

    /// Conecta ao ambiente, envia o `trama-remote` quando falta ou quando o hash não bate, abre a
    /// sessão e faz o `initialize`, e grava a data do teste. Num diretório de um workspace, roda
    /// também a conferência do caminho do checkout remoto, do remote e do HEAD, como antes de um
    /// turno.
    pub async fn test_environment(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<Tested, RuntimeError> {
        let dir = dir.into();
        let opened = self.existing_workspace(dir.clone()).await?;
        let (connection, checked) = if let Some(opened) = opened {
            self.checkout_check(opened.checkout.id, &opened.checkout.root, name)
                .await?
        } else {
            let connection = self.environment_connection(dir, name).await?;
            let mut checked = super::Preflight::default();
            if let Some(warning) = connection.initialized().await.warning {
                checked
                    .warnings
                    .push(super::preflight::login_warning(name, &warning));
            }
            (connection, checked)
        };
        let owned = name.to_string();
        self.inner
            .db
            .run(move |db| db.record_environment_test(&owned))
            .await?;
        let initialized = connection.initialized().await;
        let warnings = checked.notices().cloned().collect();
        Ok(Tested {
            version: initialized.version,
            platform: connection.installed().platform.clone(),
            uploaded: connection.installed().uploaded,
            warnings,
        })
    }

    /// A conexão deste processo com o ambiente: a aberta, ou uma nova. Cada processo abre uma
    /// sessão só com cada ambiente, sobre a conexão mestra. Num checkout de um workspace, o
    /// `initialize` leva os repositórios que um turno nele enxerga, como na conferência.
    pub async fn environment_connection(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<Arc<Connection>, RuntimeError> {
        let dir = dir.into();
        let (settings, environment) = self.declared_environment(dir.clone(), name).await?;
        let repositories = match self.existing_workspace(dir).await? {
            Some(opened) => self.repository_paths(opened.checkout.id).await?,
            None => Vec::new(),
        };
        self.connection_for(&settings, &environment, repositories)
            .await
    }

    /// A conexão deste processo com o ambiente para o `initialize` que as settings dão agora, com
    /// estes repositórios: a aberta, quando ela foi aberta com o mesmo `initialize`, ou uma nova,
    /// que substitui a que ficou velha, como depois de um caminho novo, de uma redação nova ou de
    /// outro checkout. Toda conexão com um ambiente passa por aqui.
    pub(super) async fn connection_for(
        &self,
        settings: &Settings,
        environment: &Environment,
        repositories: Vec<String>,
    ) -> Result<Arc<Connection>, RuntimeError> {
        let mut params = self.initialize_params(settings, environment).await?;
        params.repositories = repositories;
        let name = environment.name.as_str();
        let mut open = self.inner.remotes.open.lock().await;
        if let Some(connection) = open.get(name) {
            if *connection.params() == params {
                return Ok(Arc::clone(connection));
            }
            if let Some(stale) = open.remove(name) {
                stale.shutdown().await;
            }
        }
        let connection = Arc::new(self.connect_with(environment, params).await?);
        open.insert(name.to_owned(), Arc::clone(&connection));
        drop(open);
        Ok(connection)
    }

    /// Fecha a sessão deste processo com o ambiente e manda a conexão mestra sair; diz se havia
    /// uma conexão aberta.
    pub async fn disconnect_environment(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<bool, RuntimeError> {
        let (_, environment) = self.declared_environment(dir, name).await?;
        self.disconnect(&environment).await
    }

    /// Se a conexão mestra do ambiente está aberta; `None` num ambiente que não tem mestra.
    pub async fn environment_connected(&self, environment: &Environment) -> Option<bool> {
        let transport = self.transport(environment, Auth::Default).ok()?;
        transport.is_connected().await
    }

    /// Fecha a conexão do ambiente antes de uma mudança que a invalida, como uma credencial nova
    /// ou o ambiente apagado. Uma conexão que não fecha fica no aviso do log: a mudança segue.
    pub(crate) async fn close_quietly(&self, dir: PathBuf, name: &EnvironmentName) {
        if let Ok((_, environment)) = self.declared_environment(dir, name).await
            && let Err(error) = self.disconnect(&environment).await
        {
            tracing::warn!(%error, "the environment connection could not be closed");
        }
    }

    pub(crate) async fn disconnect(&self, environment: &Environment) -> Result<bool, RuntimeError> {
        let ours = self
            .inner
            .remotes
            .open
            .lock()
            .await
            .remove(environment.name.as_str());
        if let Some(connection) = &ours {
            connection.shutdown().await;
        }
        let closed = if let Some(connection) = &ours {
            connection.transport().disconnect().await?
        } else if let Ok(transport) = self.transport(environment, Auth::Default) {
            transport.disconnect().await?
        } else {
            false
        };
        Ok(closed || ours.is_some())
    }

    /// O ambiente declarado no diretório, com as settings que valem nele.
    pub(super) async fn declared_environment(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<(Settings, Environment), RuntimeError> {
        let (settings, workspace) = self.environment_settings(dir).await?;
        let found = environments(&self.inner, &settings, workspace.as_ref()).await?;
        let environment = found.named(name.as_str()).cloned().ok_or_else(|| {
            RuntimeError::UnknownEnvironment {
                name: name.to_string(),
            }
        })?;
        Ok((settings, environment))
    }

    /// Abre o transporte com a credencial do ambiente, envia o binário e começa a sessão com o
    /// `initialize` em `params`.
    async fn connect_with(
        &self,
        environment: &Environment,
        params: InitializeParams,
    ) -> Result<Connection, RuntimeError> {
        let auth = self.auth(&environment.name).await?;
        self.write_known_hosts().await?;
        let transport = self.transport(environment, auth)?;
        Ok(Client::connect(
            transport,
            &self.inner.remotes.binaries,
            REMOTE_VERSION,
            params,
        )
        .await?)
    }

    /// O transporte até o ambiente. O `wsl` só vale com o Trama no Windows (R10).
    pub(super) fn transport(
        &self,
        environment: &Environment,
        auth: Auth,
    ) -> Result<Transport, RuntimeError> {
        let target = match &environment.location {
            Location::Ssh { destination } => Target::Ssh {
                destination: destination.clone(),
                persist: environment.connection_persist.clone(),
            },
            Location::Docker { container, command } => Target::Docker {
                command: command.clone(),
                container: container.clone(),
            },
            Location::Devcontainer { path } => Target::Devcontainer {
                folder: path.clone(),
            },
            Location::Wsl => {
                return Err(RuntimeError::WslEnvironment {
                    name: environment.name.to_string(),
                });
            }
        };
        Ok(Transport::new(TransportSettings {
            name: environment.name.to_string(),
            target,
            state_dir: self.inner.instance.dir().join(STATE_DIR),
            search_path: self.inner.remotes.path.clone(),
            auth,
            timing: SshTiming {
                connect_timeout: environment.connect_timeout,
                keepalive_interval: environment.keepalive_interval,
            },
            host_key: environment.host_key.as_deref().and_then(HostKey::from_line),
        })?)
    }

    /// Como a mestra se autentica: a senha pelo askpass, que é o próprio `trama` lendo a
    /// credencial cifrada, ou a chave própria; sem credencial, o `ssh-agent` da pessoa.
    async fn auth(&self, name: &EnvironmentName) -> Result<Auth, RuntimeError> {
        let secret = self
            .inner
            .secrets
            .environment_secret(name)
            .await
            .map_err(|error| RuntimeError::Environments(error.to_string()))?;
        Ok(match secret {
            None => Auth::Default,
            Some(EnvironmentSecret::Password { .. }) => Auth::Password {
                askpass: self.inner.remotes.askpass.clone(),
                env: vec![
                    (ASKPASS_VAR.into(), name.as_str().into()),
                    (HOME_VAR.into(), self.inner.instance.dir().into()),
                ],
            },
            Some(EnvironmentSecret::PrivateKey { key }) => Auth::PrivateKey { key },
        })
    }

    /// Grava o `known_hosts` da instância com as chaves aceitas de todos os ambientes.
    async fn write_known_hosts(&self) -> Result<(), RuntimeError> {
        let states = self.inner.db.run(|db| db.environment_states()).await?;
        let accepted: Vec<(String, HostKey)> = states
            .into_iter()
            .filter_map(|state| {
                let key = HostKey::from_line(state.host_key.as_deref()?)?;
                Some((state.name, key))
            })
            .collect();
        let dir = self.inner.instance.dir().join(STATE_DIR);
        write_known_hosts(
            &dir,
            accepted.iter().map(|(name, key)| (name.as_str(), key)),
        )?;
        Ok(())
    }

    /// O `initialize` do ambiente: as fontes de redação ligadas, os padrões somados das camadas,
    /// o `allow`, os nomes dos segredos do cofre sem os valores e os valores de
    /// `environments.<nome>.env`. Nada mais do cofre nem do ambiente do processo vai.
    pub(super) async fn initialize_params(
        &self,
        settings: &Settings,
        environment: &Environment,
    ) -> Result<InitializeParams, RuntimeError> {
        let mut redaction = crate::redaction::remote(settings)?;
        redaction.vault_names = self
            .inner
            .secrets
            .list()
            .await
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| entry.name.to_string())
                    .collect()
            })
            .unwrap_or_default();
        Ok(InitializeParams {
            protocol_version: PROTOCOL_VERSION,
            trama_version: REMOTE_VERSION.to_owned(),
            kind: match environment.location {
                Location::Ssh { .. } => RemoteKind::Ssh,
                _ => RemoteKind::Container,
            },
            // Sem caminho do checkout, o cliente parte do home do lado de lá.
            root: environment.path.clone().unwrap_or_default().into(),
            // Os repositórios do checkout entram em `connection_for`.
            repositories: Vec::new(),
            redaction,
            env: environment.env.clone(),
            login_timeout_secs: Some(environment.login_timeout.as_secs()),
            file_index_refresh_secs: Some(environment.file_index_refresh.as_secs()),
            // Os nomes das variáveis de credencial de provider: o cliente redige os valores delas
            // no ambiente de lá sempre, sem depender das fontes nem do `allow`.
            provider_env_vars: credential_env_vars().map(str::to_owned).collect(),
        })
    }
}
