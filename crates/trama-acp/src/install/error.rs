//! As falhas da instalação de um agente do registry, cada uma com o motivo (G05). O `agent` de
//! cada uma é o nome do agente, como "Claude Agent".

use std::path::PathBuf;

use super::MINIMUM_NODE_MAJOR;

/// Por que o agente não foi instalado nem atualizado.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// O registry do ACP não respondeu, e não há cópia guardada dele.
    #[error("não deu para ler o registry do ACP em {url}: {reason}")]
    Registry { url: String, reason: String },
    /// O registry não lista o agente.
    #[error("o registry do ACP não lista o agente `{id}`")]
    NotInRegistry { id: &'static str },
    /// A entrada do agente no registry não tem o formato esperado.
    #[error("a entrada `{id}` do registry do ACP é inválida: {reason}")]
    MalformedEntry { id: &'static str, reason: String },
    /// O registry lista uma versão abaixo da mínima.
    #[error("o registry lista o {agent} {listed}, mas o Trama precisa do {minimum} ou mais")]
    BelowMinimum {
        agent: &'static str,
        listed: String,
        minimum: String,
    },
    /// O registry aponta outro pacote npm.
    #[error("o {agent} precisa usar o pacote npm `{expected}`, e não `{package}`")]
    WrongPackage {
        agent: &'static str,
        expected: &'static str,
        package: String,
    },
    /// Não há binário para a plataforma nem distribuição npm.
    #[error(
        "o {agent} {version} não tem binário para esta plataforma ({}) nem distribuição npm", .platform.as_deref().unwrap_or("não reconhecida")
    )]
    NoDistribution {
        agent: &'static str,
        version: String,
        platform: Option<String>,
    },
    /// O binário não vem das releases do agente.
    #[error("o binário do {agent} precisa vir das releases em {releases}, e não de {url}")]
    ForeignArchive {
        agent: &'static str,
        url: String,
        releases: String,
    },
    /// O arquivo do binário não é `.tar.gz` nem `.zip`.
    #[error("o binário do {agent} precisa vir num .tar.gz ou .zip, e não em {url}")]
    UnsupportedArchive { agent: &'static str, url: String },
    /// O comando do binário não é um caminho relativo dentro do arquivo.
    #[error(
        "o comando do {agent} precisa ser um caminho relativo dentro do arquivo, e não `{cmd}`"
    )]
    NonRelativeCommand { agent: &'static str, cmd: String },
    /// O SHA-256 do registry não é um hash em hex minúsculo.
    #[error("o SHA-256 que o registry dá para o {agent} não é válido: `{sha256}`")]
    InvalidHash { agent: &'static str, sha256: String },
    /// O arquivo baixado não tem o SHA-256 do registry.
    #[error("o SHA-256 do {agent} baixado não confere. Esperado: {expected}, recebido: {got}")]
    HashMismatch {
        agent: &'static str,
        expected: String,
        got: String,
    },
    /// O download do binário falhou.
    #[error("não deu para baixar o {agent} de {url}: {reason}")]
    Download {
        agent: &'static str,
        url: String,
        reason: String,
    },
    /// O arquivo baixado não abriu.
    #[error("não deu para abrir o arquivo do {agent}: {reason}")]
    Archive { agent: &'static str, reason: String },
    /// O arquivo não traz o comando que o registry aponta.
    #[error("o arquivo do {agent} não traz o comando `{cmd}`")]
    MissingCommand { agent: &'static str, cmd: String },
    /// Não há Node.js configurado nem no PATH do login shell.
    #[error(
        "não há Node.js no PATH do login shell, e o {agent} pelo npm precisa do Node.js {MINIMUM_NODE_MAJOR} ou mais"
    )]
    NodeNotFound { agent: &'static str },
    /// O Node.js escolhido não rodou ou não informou a versão.
    #[error("não deu para rodar o Node.js em `{}`: {reason}", .path.display())]
    NodeNotRunnable { path: PathBuf, reason: String },
    /// O Node.js escolhido é anterior ao 22.
    #[error(
        "o Node.js em `{}` é antigo demais: ele é o {version}, e o {agent} precisa do {MINIMUM_NODE_MAJOR} ou mais",
        .path.display()
    )]
    NodeTooOld {
        agent: &'static str,
        path: PathBuf,
        version: String,
    },
    /// Não há npm ao lado do Node.js nem no PATH.
    #[error("não há npm ao lado do Node.js em `{}` nem no PATH do login shell", .node.display())]
    NpmNotFound { node: PathBuf },
    /// O npm terminou com erro.
    #[error("o npm não instalou o {agent} ({termination}): {stderr}")]
    Npm {
        agent: &'static str,
        termination: String,
        stderr: String,
    },
    /// O pacote instalado pelo npm não declara o executável.
    #[error("o pacote npm do {agent} não declara o executável: {reason}")]
    NpmPackage { agent: &'static str, reason: String },
    /// A instalação não foi gravada no disco.
    #[error("não deu para gravar a instalação do agente em `{}`: {source}", .path.display())]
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
