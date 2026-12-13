//! As falhas da instalação de um agente do registry, cada uma com o motivo (G05). O `agent` de
//! cada uma é o nome do agente, como "Claude Agent".

use std::path::PathBuf;

use super::MINIMUM_NODE_MAJOR;

/// Por que o agente não foi instalado nem atualizado.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// O registry do ACP não respondeu, e não há cópia guardada dele.
    #[error("couldn't read the ACP registry at {url}: {reason}")]
    Registry { url: String, reason: String },
    /// O registry não lista o agente.
    #[error("the ACP registry doesn't list the agent `{id}`")]
    NotInRegistry { id: &'static str },
    /// A entrada do agente no registry não tem o formato esperado.
    #[error("the ACP registry entry `{id}` is invalid: {reason}")]
    MalformedEntry { id: &'static str, reason: String },
    /// O registry lista uma versão abaixo da mínima.
    #[error("the registry lists {agent} {listed}, but Trama needs {minimum} or newer")]
    BelowMinimum {
        agent: &'static str,
        listed: String,
        minimum: String,
    },
    /// O registry aponta outro pacote npm.
    #[error("{agent} must come from the npm package `{expected}`, not `{package}`")]
    WrongPackage {
        agent: &'static str,
        expected: &'static str,
        package: String,
    },
    /// Não há binário para a plataforma nem distribuição npm.
    #[error(
        "{agent} {version} has no binary for this platform ({}) and no npm distribution", .platform.as_deref().unwrap_or("unrecognized")
    )]
    NoDistribution {
        agent: &'static str,
        version: String,
        platform: Option<String>,
    },
    /// O binário não vem das releases do agente.
    #[error("the {agent} binary must come from {releases}, not from {url}")]
    ForeignArchive {
        agent: &'static str,
        url: String,
        releases: String,
    },
    /// O arquivo do binário não é `.tar.gz` nem `.zip`.
    #[error("the {agent} binary must come as a .tar.gz, a .zip or an .exe, not as {url}")]
    UnsupportedArchive { agent: &'static str, url: String },
    /// O comando do binário não é um caminho relativo dentro do arquivo.
    #[error("the {agent} command must be a relative path inside the archive, not `{cmd}`")]
    NonRelativeCommand { agent: &'static str, cmd: String },
    /// O SHA-256 do registry não é um hash em hex minúsculo.
    #[error("the SHA-256 the registry gives for {agent} is not valid: `{sha256}`")]
    InvalidHash { agent: &'static str, sha256: String },
    /// O arquivo baixado não tem o SHA-256 do registry.
    #[error(
        "the SHA-256 of the downloaded {agent} doesn't match. Expected: {expected}, got: {got}"
    )]
    HashMismatch {
        agent: &'static str,
        expected: String,
        got: String,
    },
    /// O download do binário falhou.
    #[error("couldn't download {agent} from {url}: {reason}")]
    Download {
        agent: &'static str,
        url: String,
        reason: String,
    },
    /// O arquivo baixado não abriu.
    #[error("couldn't open the {agent} archive: {reason}")]
    Archive { agent: &'static str, reason: String },
    /// O arquivo não traz o comando que o registry aponta.
    #[error("the {agent} archive doesn't have the command `{cmd}`")]
    MissingCommand { agent: &'static str, cmd: String },
    /// Não há Node.js configurado nem no PATH do login shell.
    #[error(
        "there is no Node.js on the login shell PATH, and {agent} from npm needs Node.js {MINIMUM_NODE_MAJOR} or newer"
    )]
    NodeNotFound { agent: &'static str },
    /// O Node.js escolhido não rodou ou não informou a versão.
    #[error("couldn't run the Node.js at `{}`: {reason}", .path.display())]
    NodeNotRunnable { path: PathBuf, reason: String },
    /// O Node.js escolhido é anterior ao 22.
    #[error(
        "the Node.js at `{}` is too old: it is {version}, and {agent} needs {MINIMUM_NODE_MAJOR} or newer",
        .path.display()
    )]
    NodeTooOld {
        agent: &'static str,
        path: PathBuf,
        version: String,
    },
    /// Não há npm ao lado do Node.js nem no PATH.
    #[error("there is no npm next to the Node.js at `{}` nor on the login shell PATH", .node.display())]
    NpmNotFound { node: PathBuf },
    /// O npm terminou com erro.
    #[error("npm didn't install {agent} ({termination})")]
    Npm {
        agent: &'static str,
        termination: String,
    },
    /// O pacote instalado pelo npm não declara o executável.
    #[error("the {agent} npm package doesn't declare its executable: {reason}")]
    NpmPackage { agent: &'static str, reason: String },
    /// A instalação não foi gravada no disco.
    #[error("couldn't write the agent installation at `{}`: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl InstallError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
