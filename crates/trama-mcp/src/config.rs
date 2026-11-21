//! A declaração de um servidor MCP, de onde os servidores stdio de uma thread sobem e os tempos
//! das conexões (I34).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

/// Um servidor MCP declarado, pelo nome que a pessoa deu a ele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub name: String,
    pub transport: Transport,
}

/// Como o Trama fala com o servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    /// Um processo local que fala MCP pelo stdin e pelo stdout (I25).
    Stdio {
        /// O executável: um caminho, ou um nome procurado no `PATH` do ambiente de [`Launch`].
        command: String,
        args: Vec<String>,
        /// As variáveis que entram por cima do ambiente de [`Launch`].
        env: BTreeMap<String, String>,
    },
    /// Um servidor remoto que fala Streamable HTTP (I25).
    Http {
        url: String,
        /// Os headers de cada request, como o `Authorization` de um bearer (I29).
        headers: BTreeMap<String, String>,
    },
}

/// De onde os servidores stdio de uma thread sobem: o diretório de trabalho, que é a raiz do
/// checkout, e o ambiente, que vem sem as credenciais dos providers (I34).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

/// Os tempos das conexões, com os padrões do Claude Code (I34). `None` é sem prazo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Quanto um servidor tem para subir e responder ao começo do protocolo.
    pub connect: Option<Duration>,
    /// Quanto cada request do protocolo que não é a chamada de uma tool, como a listagem das
    /// tools, espera a resposta.
    pub request: Option<Duration>,
    /// Quanto a chamada de uma tool de um servidor stdio espera sem resposta nem progresso. A
    /// chamada inteira não tem teto.
    pub stdio_idle: Option<Duration>,
    /// O mesmo prazo, para a chamada de uma tool de um servidor por HTTP.
    pub http_idle: Option<Duration>,
    /// Quantas vezes seguidas o Trama tenta reconectar um servidor que caiu.
    pub max_reconnects: u32,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Some(Duration::from_secs(30)),
            request: Some(Duration::from_secs(60)),
            stdio_idle: Some(Duration::from_secs(30 * 60)),
            http_idle: Some(Duration::from_secs(5 * 60)),
            max_reconnects: 5,
        }
    }
}

impl Timeouts {
    /// Quanto a chamada de uma tool espera sem resposta nem progresso, pelo transporte.
    pub const fn idle(&self, transport: &Transport) -> Option<Duration> {
        match transport {
            Transport::Stdio { .. } => self.stdio_idle,
            Transport::Http { .. } => self.http_idle,
        }
    }
}
