//! As falhas da instalação do Claude Agent, cada uma com o motivo (G05).

use std::path::PathBuf;

use super::{AGENT_ID, MINIMUM_NODE_MAJOR, MINIMUM_VERSION, NPM_PACKAGE};

/// Por que o Claude Agent não foi instalado nem atualizado.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// O registry do ACP não respondeu, e não há cópia guardada dele.
    #[error("não deu para ler o registry do ACP em {url}: {reason}")]
    Registry { url: String, reason: String },
    /// O registry não lista o Claude Agent.
    #[error("o registry do ACP não lista o agente `{AGENT_ID}`")]
    NotInRegistry,
    /// A entrada do Claude Agent no registry não tem o formato esperado.
    #[error("a entrada `{AGENT_ID}` do registry do ACP é inválida: {reason}")]
    MalformedEntry { reason: String },
    /// O registry lista uma versão abaixo da mínima.
    #[error(
        "o registry lista o Claude Agent {listed}, mas o Trama precisa do {MINIMUM_VERSION} ou mais"
    )]
    BelowMinimum { listed: String },
    /// O registry aponta outro pacote npm.
    #[error("o Claude Agent precisa usar o pacote npm `{NPM_PACKAGE}`, e não `{package}`")]
    WrongPackage { package: String },
    /// Não há binário para a plataforma nem distribuição npm.
    #[error(
        "o Claude Agent {version} não tem binário para esta plataforma ({}) nem distribuição npm", .platform.as_deref().unwrap_or("não reconhecida")
    )]
    NoDistribution {
        version: String,
        platform: Option<String>,
    },
    /// O binário não vem das releases do `claude-agent-acp`.
    #[error("o binário do Claude Agent precisa vir das releases em {releases}, e não de {url}")]
    ForeignArchive { url: String, releases: String },
    /// O arquivo do binário não é `.tar.gz` nem `.zip`.
    #[error("o binário do Claude Agent precisa vir num .tar.gz ou .zip, e não em {url}")]
    UnsupportedArchive { url: String },
    /// O comando do binário não é um caminho relativo dentro do arquivo.
    #[error(
        "o comando do Claude Agent precisa ser um caminho relativo dentro do arquivo, e não `{cmd}`"
    )]
    NonRelativeCommand { cmd: String },
    /// O SHA-256 do registry não é um hash em hex minúsculo.
    #[error("o SHA-256 que o registry dá para o Claude Agent não é válido: `{sha256}`")]
    InvalidHash { sha256: String },
    /// O arquivo baixado não tem o SHA-256 do registry.
    #[error("o SHA-256 do Claude Agent baixado não confere. Esperado: {expected}, recebido: {got}")]
    HashMismatch { expected: String, got: String },
    /// O download do binário falhou.
    #[error("não deu para baixar o Claude Agent de {url}: {reason}")]
    Download { url: String, reason: String },
    /// O arquivo baixado não abriu.
    #[error("não deu para abrir o arquivo do Claude Agent: {reason}")]
    Archive { reason: String },
    /// O arquivo não traz o comando que o registry aponta.
    #[error("o arquivo do Claude Agent não traz o comando `{cmd}`")]
    MissingCommand { cmd: String },
    /// Não há Node.js configurado nem no PATH do login shell.
    #[error(
        "não há Node.js no PATH do login shell, e o Claude Agent pelo npm precisa do Node.js {MINIMUM_NODE_MAJOR} ou mais"
    )]
    NodeNotFound,
    /// O Node.js escolhido não rodou ou não informou a versão.
    #[error("não deu para rodar o Node.js em `{}`: {reason}", .path.display())]
    NodeNotRunnable { path: PathBuf, reason: String },
    /// O Node.js escolhido é anterior ao 22.
    #[error(
        "o Node.js em `{}` é antigo demais: ele é o {version}, e o Claude Agent precisa do {MINIMUM_NODE_MAJOR} ou mais",
        .path.display()
    )]
    NodeTooOld { path: PathBuf, version: String },
    /// Não há npm ao lado do Node.js nem no PATH.
    #[error("não há npm ao lado do Node.js em `{}` nem no PATH do login shell", .node.display())]
    NpmNotFound { node: PathBuf },
    /// O npm terminou com erro.
    #[error("o npm não instalou o Claude Agent ({termination}): {stderr}")]
    Npm { termination: String, stderr: String },
    /// O pacote instalado pelo npm não declara o executável.
    #[error("o pacote npm do Claude Agent não declara o executável: {reason}")]
    NpmPackage { reason: String },
    /// A instalação não foi gravada no disco.
    #[error("não deu para gravar a instalação do Claude Agent em `{}`: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl InstallError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| InstallError::Io { path, source }
    }
}
