//! Por que uma conexão, um envio ou uma chamada a um ambiente falhou.

use std::io;
use std::path::PathBuf;

/// Por que o cliente dos ambientes não conseguiu o que pediram. As mensagens dizem o ambiente e,
/// quando a pessoa pode resolver, o que rodar.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// O destino, o container ou a pasta não valem como argumento.
    #[error("o ambiente `{name}` não vale: {reason}")]
    InvalidTarget { name: String, reason: String },
    /// O ambiente ainda não tem chave do host aceita (J06).
    #[error(
        "a chave do host do ambiente `{name}` ainda não foi aceita: rode `trama env test {name}` \
         num terminal para conferir a impressão digital e aceitá-la"
    )]
    HostKeyNotAccepted { name: String },
    /// O host mostrou uma chave diferente da aceita, ou a aceita não vale mais (J06).
    #[error(
        "a chave do host do ambiente `{name}` não é a aceita: rode `trama env test {name}` num \
         terminal para conferir a impressão digital nova"
    )]
    HostKeyChanged { name: String },
    /// A conexão sem autenticação não trouxe a chave do host.
    #[error("o ambiente `{name}` não mostrou a chave do host: {detail}")]
    NoHostKey { name: String, detail: String },
    /// Um programa não subiu.
    #[error("o `{program}` do ambiente `{name}` não rodou: {source}")]
    Spawn {
        name: String,
        program: String,
        #[source]
        source: io::Error,
    },
    /// Um comando do transporte ou do envio falhou.
    #[error("{what} do ambiente `{name}` falhou: {detail}")]
    Failed {
        name: String,
        what: String,
        detail: String,
    },
    /// Não há `trama-remote` para o sistema e a arquitetura do ambiente ao lado do executável
    /// (J10).
    #[error(
        "falta o binário do trama-remote para {os} {arch}, o sistema e a arquitetura do ambiente \
         `{name}`: era esperado em {}",
        path.display()
    )]
    MissingBinary {
        name: String,
        os: String,
        arch: String,
        path: PathBuf,
    },
    /// O binário local não se leu.
    #[error("o binário do trama-remote em {} não se leu: {source}", path.display())]
    LocalBinary {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// O cliente remoto respondeu fora do protocolo, ou a sessão fechou.
    #[error("a sessão com o trama-remote do ambiente `{name}` falhou: {detail}")]
    Session { name: String, detail: String },
    /// O cliente remoto respondeu com um erro.
    #[error("o trama-remote do ambiente `{name}` recusou `{method}`: {message}")]
    Remote {
        name: String,
        method: String,
        code: i64,
        message: String,
    },
    /// A sessão caiu com a chamada em andamento, e a reconexão abriu outra para as próximas: a
    /// chamada não é reenviada (R20).
    #[error(
        "a conexão com o ambiente `{name}` caiu durante `{method}`: o efeito do comando é \
         desconhecido, e ele não foi repetido; o Trama reconectou, e as próximas chamadas usam a \
         conexão nova"
    )]
    Dropped { name: String, method: String },
    /// A sessão caiu, e a única reconexão da chamada também falhou (R20).
    #[error(
        "o ambiente `{name}` ficou indisponível: a conexão caiu{} e a reconexão falhou: \
         {detail}{}",
        if *.in_flight { format!(" durante `{}`", .method) } else { String::new() },
        if *.in_flight { "; o efeito do comando é desconhecido" } else { "" }
    )]
    Unavailable {
        name: String,
        method: String,
        /// Se a chamada já tinha sido enviada quando a sessão caiu.
        in_flight: bool,
        detail: String,
    },
    /// Um arquivo da pasta da instância não se gravou.
    #[error("a pasta dos ambientes em {} não se gravou: {source}", path.display())]
    State {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}
