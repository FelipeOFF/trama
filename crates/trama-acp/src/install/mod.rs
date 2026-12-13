//! A instalação e a atualização dos agentes do registry do ACP, como na referência (G05, L141):
//! o Claude Agent (`claude-agent-acp`) e os outros da [`allowlist`], cada um com a sua política.
//!
//! O [`Installer`] tira a versão do registry público do ACP (com cache e `ETag`), prefere o binário
//! de release da plataforma, conferido pelo SHA-256 do registry, e cai no npm com o Node.js do
//! sistema quando não há binário. Cada versão fica num diretório próprio dentro da pasta do
//! agente, com o id dele no registry, e um ponteiro diz qual é a atual:
//!
//! ```text
//! <raiz>/registry.json                    a cópia do registry, com o ETag
//! <raiz>/npm-cache/                       o cache do npm
//! <raiz>/claude-acp/cached-installation   o nome do diretório da instalação atual
//! <raiz>/claude-acp/update-check.json     a última checagem do registry
//! <raiz>/claude-acp/agent-XXXX/           uma instalação, com o installation.json
//! ```
//!
//! [`Installation::from_env`] troca tudo isso pelo executável de `TRAMA_CLAUDE_ACP_EXECUTABLE`,
//! que tem a versão conferida quando sobe.

pub mod allowlist;
mod binary;
mod error;
mod npm;
mod registry;

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use allowlist::Policy;
pub use error::InstallError;

use crate::{Agent, AgentCommand, Error, RelativeExecutable};
use registry::{Release, Source};

/// O id do Claude Agent no registry do ACP.
pub const AGENT_ID: &str = "claude-acp";
/// O pacote npm do Claude Agent, com o nome exato.
pub const NPM_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp";
/// A versão mínima do Claude Agent.
pub const MINIMUM_VERSION: &str = "0.100.0";
/// A versão mínima do Node.js para a instalação pelo npm.
pub const MINIMUM_NODE_MAJOR: u64 = 22;
/// O registry público do ACP.
pub const REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
/// O prefixo das releases do `claude-agent-acp` no GitHub, de onde o binário precisa vir.
pub const RELEASES_URL: &str =
    "https://github.com/agentclientprotocol/claude-agent-acp/releases/download/";
fn http_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
}

/// De quanto em quanto tempo [`Installer::update`] pergunta ao registry.
pub const CHECK_EVERY: Duration = Duration::from_hours(1);

const POINTER: &str = "cached-installation";
const UPDATE_CHECK: &str = "update-check.json";
const RECORD: &str = "installation.json";
const PREFIX: &str = "agent-";

pub(crate) const fn minimum_version() -> semver::Version {
    semver::Version::new(0, 100, 0)
}

/// A chave da plataforma no registry do ACP, como `darwin-aarch64`, ou `None` onde o Claude
/// Agent não publica binário.
pub fn platform() -> Option<&'static str> {
    use std::env::consts::{ARCH, OS};
    platform_for(OS, ARCH, cfg!(target_env = "musl"))
}

fn platform_for(os: &str, arch: &str, musl: bool) -> Option<&'static str> {
    Some(match (os, arch, musl) {
        ("macos", "aarch64", _) => "darwin-aarch64",
        ("macos", "x86_64", _) => "darwin-x86_64",
        ("linux", "aarch64", false) => "linux-aarch64",
        ("linux", "x86_64", false) => "linux-x86_64",
        ("linux", "aarch64", true) => "linux-aarch64-musl",
        ("linux", "x86_64", true) => "linux-x86_64-musl",
        ("windows", "aarch64", _) => "windows-aarch64",
        ("windows", "x86_64", _) => "windows-x86_64",
        _ => return None,
    })
}

#[cfg(test)]
#[path = "platform_tests.rs"]
mod platform_tests;

/// Instala e atualiza um agente do registry numa raiz própria.
#[derive(Debug, Clone)]
pub struct Installer {
    root: PathBuf,
    policy: Policy,
    registry_url: String,
    releases_url: Vec<String>,
    platform: Option<String>,
    node: Option<PathBuf>,
    environment: Vec<(OsString, OsString)>,
    check_every: Duration,
    http: Result<reqwest::Client, Arc<reqwest::Error>>,
}

impl Installer {
    /// Um instalador do Claude Agent em `root`, com o registry e as releases públicos, a
    /// plataforma desta máquina, o Node.js do PATH e a checagem a cada [`CHECK_EVERY`].
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::for_agent(root, allowlist::CLAUDE_AGENT)
    }

    /// Um instalador do agente da `policy` em `root`, como [`Installer::new`].
    pub fn for_agent(root: impl Into<PathBuf>, policy: Policy) -> Self {
        Self {
            root: root.into(),
            policy,
            registry_url: REGISTRY_URL.to_owned(),
            releases_url: policy
                .releases
                .iter()
                .map(|&prefix| prefix.to_owned())
                .collect(),
            platform: platform().map(str::to_owned),
            node: None,
            environment: Vec::new(),
            check_every: CHECK_EVERY,
            http: http_builder().build().map_err(Arc::new),
        }
    }

    /// Outro endereço do registry.
    #[must_use]
    pub fn registry_url(mut self, url: impl Into<String>) -> Self {
        self.registry_url = url.into();
        self
    }

    /// Outro prefixo das releases de onde o binário pode vir, no lugar dos da política.
    #[must_use]
    pub fn releases_url(mut self, prefix: impl Into<String>) -> Self {
        self.releases_url = vec![prefix.into()];
        self
    }

    /// A política do agente que este instalador instala.
    pub const fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Outra chave de plataforma do registry.
    #[must_use]
    pub fn platform(mut self, platform: impl Into<String>) -> Self {
        self.platform = Some(platform.into());
        self
    }

    /// O Node.js configurado para o npm; sem ele, vale o primeiro `node` do PATH do ambiente.
    #[must_use]
    pub fn node(mut self, node: impl Into<PathBuf>) -> Self {
        self.node = Some(node.into());
        self
    }

    /// O ambiente do login shell da pessoa, o único com que o Node.js, o npm e o agente das
    /// instalações deste instalador rodam (G06).
    #[must_use]
    pub fn environment<K, V>(mut self, environment: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.environment = environment
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        self
    }

    /// Outro intervalo entre as checagens de [`Installer::update`].
    #[must_use]
    pub const fn check_every(mut self, interval: Duration) -> Self {
        self.check_every = interval;
        self
    }

    /// A instalação atual, se o ponteiro aponta uma que ainda está no disco.
    pub fn current(&self) -> Option<Installation> {
        let name = std::fs::read_to_string(self.agent_root().join(POINTER)).ok()?;
        let dir = self.agent_root().join(name.trim());
        let installation = Installation::read(&dir, self.policy.id)
            .map(|installation| installation.environment(self.environment.clone()));
        if installation.is_none() {
            tracing::info!(
                "could not remember the {} installation at {}; installing it again",
                self.policy.name,
                dir.display()
            );
        }
        installation
    }

    /// A instalação atual ou, sem ela, a versão que o registry lista, instalada agora.
    pub async fn install(&self) -> Result<Installation, InstallError> {
        if let Some(current) = self.current() {
            return Ok(current);
        }
        let _guard = self.lock().await?;
        if let Some(current) = self.current() {
            return Ok(current);
        }
        let release = self.release().await?;
        let installation = self.install_release(&release).await?;
        self.point_to(&installation)?;
        self.record_check(&release.version)?;
        Ok(installation)
    }

    /// Pergunta ao registry, se a última checagem passou do intervalo, e instala a versão nova,
    /// se há uma, num diretório novo, para onde o ponteiro passa. A instalação anterior fica no
    /// disco enquanto alguém a segura. Sem instalação atual, não faz nada: isso é
    /// [`Installer::install`].
    pub async fn update(&self) -> Result<Option<Update>, InstallError> {
        let _guard = self.lock().await?;
        let Some(previous) = self.current() else {
            return Ok(None);
        };
        if !self.check_is_due() {
            return Ok(None);
        }
        let release = self.release().await?;
        self.record_check(&release.version)?;
        let newer = previous
            .version()
            .and_then(|version| semver::Version::parse(version).ok())
            .is_none_or(|installed| release.version > installed);
        if !newer {
            return Ok(None);
        }
        let current = self.install_release(&release).await?;
        self.point_to(&current)?;
        self.prune_locked();
        Ok(Some(Update {
            installer: self.clone(),
            previous,
            current,
        }))
    }

    /// Apaga as instalações que não são a atual e que ninguém segura.
    pub fn prune(&self) {
        let Ok(guard) = self.lock_file() else { return };
        if guard.try_lock().is_ok() {
            self.prune_locked();
        }
    }

    fn prune_locked(&self) {
        let current = std::fs::read_to_string(self.agent_root().join(POINTER)).ok();
        let Ok(entries) = std::fs::read_dir(self.agent_root()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_installation = name.to_string_lossy().starts_with(PREFIX);
            let is_current = current.as_deref().map(str::trim) == name.to_str();
            let path = entry.path();
            if is_installation && !is_current {
                let Ok(lease) = lease_file(&path) else {
                    continue;
                };
                if lease.try_lock().is_ok()
                    && let Err(error) = std::fs::remove_dir_all(&path)
                {
                    tracing::warn!("could not remove {}: {error}", path.display());
                }
            }
        }
    }

    fn lock_file(&self) -> Result<File, InstallError> {
        let root = self.agent_root();
        std::fs::create_dir_all(&root).map_err(InstallError::io(&root))?;
        let path = root.join(".install.lock");
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(InstallError::io(&path))
    }

    async fn lock(&self) -> Result<File, InstallError> {
        let guard = self.lock_file()?;
        loop {
            match guard.try_lock() {
                Ok(()) => return Ok(guard),
                Err(TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(TryLockError::Error(error)) => {
                    return Err(InstallError::io(self.agent_root())(error));
                }
            }
        }
    }

    fn http(&self) -> Result<&reqwest::Client, InstallError> {
        self.http.as_ref().map_err(|error| InstallError::Registry {
            url: self.registry_url.clone(),
            reason: error.to_string(),
        })
    }

    async fn release(&self) -> Result<Release, InstallError> {
        std::fs::create_dir_all(&self.root).map_err(InstallError::io(&self.root))?;
        let registry = registry::fetch(
            self.http()?,
            &self.registry_url,
            &self.root.join("registry.json"),
        )
        .await?;
        registry::release(
            &registry,
            &self.policy,
            self.platform.as_deref(),
            &self.releases_url,
        )
    }

    async fn install_release(&self, release: &Release) -> Result<Installation, InstallError> {
        let agent_root = self.agent_root();
        std::fs::create_dir_all(&agent_root).map_err(InstallError::io(&agent_root))?;
        // Apagado sozinho se a instalação falha no meio.
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(&agent_root)
            .map_err(InstallError::io(&agent_root))?;
        let version = release.version.to_string();
        let (agent_id, agent) = (self.policy.id.to_owned(), self.policy.name);
        let arguments = release.args.clone();
        let record = match &release.source {
            Source::Binary(binary) => {
                let program = binary::install(agent, binary, dir.path()).await?;
                Record {
                    agent_id,
                    distribution: Distribution::Binary,
                    package: binary.archive.to_string(),
                    version,
                    integrity: Some(format!("sha256-{}", binary.sha256)),
                    program,
                    args: Vec::new(),
                    arguments,
                }
            }
            Source::Npm { package } => {
                let node = npm::node(agent, self.node.as_deref(), &self.environment).await?;
                let cache = self.root.join("npm-cache");
                let spec = npm::Package {
                    agent,
                    spec: package,
                    name: self.policy.npm_package.unwrap_or_default(),
                    bin: self.policy.npm_bin,
                };
                let script =
                    npm::install(&node, &spec, dir.path(), &cache, &self.environment).await?;
                Record {
                    agent_id,
                    distribution: Distribution::Npm,
                    package: package.clone(),
                    version,
                    integrity: None,
                    program: node,
                    args: vec![script],
                    arguments,
                }
            }
        };
        let path = dir.path().join(RECORD);
        serde_json::to_vec_pretty(&record)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&path, bytes))
            .map_err(InstallError::io(&path))?;
        Ok(Installation::installed(dir.keep(), record)?.environment(self.environment.clone()))
    }

    fn point_to(&self, installation: &Installation) -> Result<(), InstallError> {
        let name = installation
            .dir()
            .and_then(Path::file_name)
            .ok_or_else(|| {
                InstallError::io(self.agent_root())(std::io::Error::other(
                    "a instalação não tem diretório próprio",
                ))
            })?;
        write_atomically(&self.agent_root().join(POINTER), name.as_encoded_bytes())
    }

    fn check_is_due(&self) -> bool {
        let checked_at = std::fs::read(self.agent_root().join(UPDATE_CHECK))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<UpdateCheck>(&bytes).ok())
            .map(|check| UNIX_EPOCH + Duration::from_secs(check.checked_at));
        checked_at.is_none_or(|checked_at| {
            SystemTime::now()
                .duration_since(checked_at)
                .is_ok_and(|elapsed| elapsed >= self.check_every)
        })
    }

    fn record_check(&self, version: &semver::Version) -> Result<(), InstallError> {
        let check = UpdateCheck {
            registry_version: version.to_string(),
            checked_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
        };
        let path = self.agent_root().join(UPDATE_CHECK);
        let bytes = serde_json::to_vec(&check)
            .map_err(std::io::Error::other)
            .map_err(InstallError::io(&path))?;
        write_atomically(&path, &bytes)
    }

    fn agent_root(&self) -> PathBuf {
        self.root.join(self.policy.id)
    }
}

/// A última checagem do registry.
#[derive(Debug, Serialize, Deserialize)]
struct UpdateCheck {
    registry_version: String,
    checked_at: u64,
}

/// O `installation.json` de uma instalação.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    agent_id: String,
    distribution: Distribution,
    /// O arquivo de release baixado ou o pacote npm com a versão.
    package: String,
    version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    integrity: Option<String>,
    program: PathBuf,
    #[serde(default)]
    args: Vec<PathBuf>,
    /// Os argumentos do registry, que vêm depois de `args`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    arguments: Vec<String>,
}

/// De onde veio o agente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Distribution {
    /// O binário de release da plataforma.
    Binary,
    /// O pacote npm, rodando no Node.js do sistema.
    Npm,
    /// O executável de `TRAMA_CLAUDE_ACP_EXECUTABLE`.
    Override,
}

/// Um agente instalado, pronto para subir.
///
/// Enquanto um valor (ou um clone) existe, [`Installer::prune`] não apaga o diretório dele:
/// o agente mantém esse lease por conta própria enquanto existe, inclusive entre processos.
#[derive(Debug, Clone)]
pub struct Installation {
    distribution: Distribution,
    version: Option<String>,
    command: AgentCommand,
    dir: Option<PathBuf>,
    _lease: Option<Arc<File>>,
}

impl Installation {
    /// O executável que `TRAMA_CLAUDE_ACP_EXECUTABLE` aponta no ambiente de lançamento, se ela
    /// existe.
    pub fn from_env() -> Result<Option<Self>, RelativeExecutable> {
        Ok(AgentCommand::from_env()?.map(Self::from_command))
    }

    /// O executável com o valor de `TRAMA_CLAUDE_ACP_EXECUTABLE`; só um caminho absoluto vale.
    pub fn from_override(value: &OsStr) -> Result<Self, RelativeExecutable> {
        AgentCommand::from_override(value).map(Self::from_command)
    }

    const fn from_command(command: AgentCommand) -> Self {
        Self {
            distribution: Distribution::Override,
            version: None,
            command,
            dir: None,
            _lease: None,
        }
    }

    fn installed(dir: PathBuf, record: Record) -> Result<Self, InstallError> {
        let lease = lease_file(&dir)?;
        lease.lock_shared().map_err(InstallError::io(&dir))?;
        Ok(Self {
            distribution: record.distribution,
            version: Some(record.version),
            command: {
                let mut command = AgentCommand::new(record.program);
                if record.agent_id == AGENT_ID {
                    command = command.claude_agent();
                }
                command.args = record
                    .args
                    .into_iter()
                    .map(PathBuf::into_os_string)
                    .chain(record.arguments.into_iter().map(OsString::from))
                    .collect();
                command
            },
            dir: Some(dir),
            _lease: Some(Arc::new(lease)),
        })
    }

    fn read(dir: &Path, agent_id: &str) -> Option<Self> {
        let bytes = std::fs::read(dir.join(RECORD)).ok()?;
        let record: Record = serde_json::from_slice(&bytes).ok()?;
        (record.agent_id == agent_id && record.program.is_file())
            .then(|| Self::installed(dir.to_owned(), record).ok())
            .flatten()
            .filter(|installation| installation.command.program.is_file())
    }

    pub const fn distribution(&self) -> Distribution {
        self.distribution
    }

    /// A versão instalada; o executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` só a informa quando
    /// sobe.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// O comando que sobe o agente.
    pub const fn command(&self) -> &AgentCommand {
        &self.command
    }

    /// O ambiente com que o agente sobe, em geral o do login shell da pessoa; a chave de API da
    /// Anthropic fica de fora (G06). As instalações do [`Installer`] já vêm com o dele.
    #[must_use]
    pub fn environment<K, V>(mut self, environment: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.command = self.command.envs(environment);
        self
    }

    /// Marca o comando como o do Gemini CLI, com o arquivo de settings de sistema `settings`
    /// ([`AgentCommand::gemini_cli`]).
    #[must_use]
    pub fn gemini_cli(mut self, settings: impl Into<PathBuf>) -> Self {
        self.command = self.command.gemini_cli(settings);
        self
    }

    /// O diretório da instalação; o executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` não tem.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Sobe o agente. O executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` precisa informar no
    /// `initialize` uma versão a partir de [`MINIMUM_VERSION`].
    pub async fn start(&self) -> Result<Agent, Error> {
        Agent::start_installed(self.clone(), crate::StartReason::FirstUse).await
    }
}

/// Uma atualização instalada: o ponteiro já aponta a versão nova.
#[derive(Debug)]
pub struct Update {
    installer: Installer,
    previous: Installation,
    current: Installation,
}

/// O agente que subiu depois de uma atualização.
#[derive(Debug)]
pub struct Started {
    pub agent: Agent,
    /// A instalação de onde ele subiu: a nova, ou a anterior se a nova não subiu.
    pub installation: Installation,
    /// Por que a versão nova não subiu, quando o agente é o da instalação anterior.
    pub failed_update: Option<Error>,
}

impl Update {
    /// A instalação que o ponteiro apontava antes.
    pub const fn previous(&self) -> &Installation {
        &self.previous
    }

    /// A instalação nova.
    pub const fn current(&self) -> &Installation {
        &self.current
    }

    /// Sobe a versão nova; se ela não sobe, volta o ponteiro à anterior e sobe a anterior.
    pub async fn start(self) -> Result<Started, Error> {
        Box::pin(self.start_until(None)).await
    }

    /// Como [`Update::start`], com um prazo para cada processo responder ao `initialize`: a
    /// versão nova que não responde a tempo conta como uma que não sobe, e a anterior que não
    /// responde falha com [`Error::NoAnswer`]. Um processo fora do prazo é encerrado.
    pub async fn start_until(
        self,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<Started, Error> {
        let first = Agent::start_installed(self.current.clone(), crate::StartReason::Update);
        match within(deadline, first).await {
            Ok(agent) => Ok(Started {
                agent,
                installation: self.current,
                failed_update: None,
            }),
            Err(error) => {
                tracing::warn!(
                    "the {} update failed to start; starting its previous installation",
                    self.installer.policy.name
                );
                let previous = self.roll_back().await?;
                let again =
                    Agent::start_installed(previous.clone(), crate::StartReason::UpdateFailed);
                let agent = within(deadline, again).await?;
                Ok(Started {
                    agent,
                    installation: previous,
                    failed_update: Some(error),
                })
            }
        }
    }

    /// Volta o ponteiro à instalação anterior se ele ainda aponta esta atualização.
    /// Uma atualização posterior mantém o ponteiro dela.
    pub async fn roll_back(self) -> Result<Installation, InstallError> {
        let _guard = self.installer.lock().await?;
        let Self {
            installer,
            previous,
            current,
        } = self;
        if installer.current().as_ref().and_then(Installation::dir) == current.dir() {
            installer.point_to(&previous)?;
        }
        drop(current);
        installer.prune_locked();
        Ok(previous)
    }
}

/// The agent that `start` brings up, or [`Error::NoAnswer`] once the deadline passes, which drops
/// the starting process and ends it.
async fn within(
    deadline: Option<tokio::time::Instant>,
    start: impl Future<Output = Result<Agent, Error>>,
) -> Result<Agent, Error> {
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, start)
            .await
            .unwrap_or(Err(Error::NoAnswer {
                method: "initialize",
            })),
        None => start.await,
    }
}

fn lease_file(dir: &Path) -> Result<File, InstallError> {
    let path = dir.join(".lease");
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(InstallError::io(&path))
}

/// Grava `bytes` em `path` por um arquivo ao lado, trocado de uma vez.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), InstallError> {
    let parent = path.parent().ok_or_else(|| {
        InstallError::io(path)(std::io::Error::other(
            "o arquivo da instalação não tem diretório pai",
        ))
    })?;
    let mut staging = tempfile::NamedTempFile::new_in(parent).map_err(InstallError::io(parent))?;
    staging.write_all(bytes).map_err(InstallError::io(path))?;
    staging
        .persist(path)
        .map_err(|error| InstallError::io(path)(error.error))?;
    Ok(())
}
