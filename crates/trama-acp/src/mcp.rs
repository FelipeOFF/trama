//! Os servidores MCP que a sessão manda ao agente no `session/new` e no `session/resume` (I48,
//! I60).
//!
//! Só vão os transportes que o agente anuncia no `initialize`: no ACP v2, `session.mcp.stdio` e
//! `session.mcp.http`; no v1, o stdio sempre e o http com `mcpCapabilities.http`. No v2, o
//! `command` de um servidor stdio vai com o caminho absoluto: um comando sem barra é procurado no
//! PATH do servidor e depois no do agente, e um com barra parte do checkout. O que não vai fica em
//! [`Session::mcp_left_out`](crate::Session::mcp_left_out), com o motivo.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema as wire;
use agent_client_protocol::v2::schema;

/// Um servidor MCP que a sessão manda ao agente, com os textos já expandidos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServer {
    /// Um processo que o agente sobe e com que fala pelo stdin e pelo stdout.
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    /// Um servidor remoto por Streamable HTTP, com os headers na ordem em que vão.
    Http {
        name: String,
        url: String,
        headers: Vec<(String, String)>,
    },
}

impl McpServer {
    /// O nome com que o agente vê o servidor.
    pub fn name(&self) -> &str {
        match self {
            Self::Stdio { name, .. } | Self::Http { name, .. } => name,
        }
    }
}

/// Um servidor que ficou fora da sessão, e por quê.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpLeftOut {
    /// O agente não anuncia o transporte do servidor.
    #[error(
        "o servidor MCP `{name}` ficou fora da sessão: o agente não anuncia o transporte {transport}"
    )]
    Transport {
        name: String,
        transport: &'static str,
    },
    /// O ACP v2 pede o caminho absoluto, e o comando não está no PATH.
    #[error(
        "o servidor MCP `{name}` ficou fora da sessão: o comando `{command}` não está no PATH do \
         agente, e o ACP v2 pede o caminho absoluto dele"
    )]
    Command { name: String, command: String },
}

impl McpLeftOut {
    /// O nome do servidor que ficou de fora.
    pub fn name(&self) -> &str {
        match self {
            Self::Transport { name, .. } | Self::Command { name, .. } => name,
        }
    }
}

/// Os transportes MCP que o agente anuncia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transports {
    stdio: bool,
    http: bool,
}

impl Transports {
    /// Os transportes da resposta do `initialize`, já no formato do v2.
    pub fn of(init: &schema::InitializeResponse) -> Self {
        let mcp = init
            .capabilities
            .session
            .as_ref()
            .and_then(|session| session.mcp.as_ref());
        Self {
            stdio: mcp.is_some_and(|mcp| mcp.stdio.is_some()),
            http: mcp.is_some_and(|mcp| mcp.http.is_some()),
        }
    }

    /// Se o agente anuncia o stdio.
    pub const fn stdio(self) -> bool {
        self.stdio
    }

    /// As capabilities do v2 com os transportes do v1: o stdio, que todo agente do v1 fala, e o
    /// http, quando ele anuncia.
    pub fn v1(capabilities: &wire::McpCapabilities) -> schema::McpCapabilities {
        let mcp = schema::McpCapabilities::new().stdio(schema::McpStdioCapabilities::new());
        if capabilities.http {
            mcp.http(schema::McpHttpCapabilities::new())
        } else {
            mcp
        }
    }

    fn admits(self, server: &McpServer) -> Result<(), McpLeftOut> {
        let (announced, transport) = match server {
            McpServer::Stdio { .. } => (self.stdio, "stdio"),
            McpServer::Http { .. } => (self.http, "http"),
        };
        if announced {
            Ok(())
        } else {
            Err(McpLeftOut::Transport {
                name: server.name().to_owned(),
                transport,
            })
        }
    }
}

/// Onde o comando de um servidor stdio é procurado: o PATH do agente e o checkout da sessão.
#[derive(Debug, Clone, Copy)]
pub struct Lookup<'a> {
    pub path: Option<&'a OsStr>,
    pub cwd: &'a Path,
}

/// Os servidores no formato do v2, os que o agente aceita, e os que ficaram de fora.
pub fn v2(
    servers: &[McpServer],
    transports: Transports,
    lookup: Lookup<'_>,
) -> (Vec<schema::McpServer>, Vec<McpLeftOut>) {
    let mut sent = Vec::new();
    let mut left_out = Vec::new();
    for server in servers {
        match transports
            .admits(server)
            .and_then(|()| v2_server(server, lookup))
        {
            Ok(server) => sent.push(server),
            Err(reason) => left_out.push(reason),
        }
    }
    (sent, left_out)
}

fn v2_server(server: &McpServer, lookup: Lookup<'_>) -> Result<schema::McpServer, McpLeftOut> {
    Ok(match server {
        McpServer::Stdio {
            name,
            command,
            args,
            env,
        } => {
            let path = absolute(command, env, lookup).ok_or_else(|| McpLeftOut::Command {
                name: name.clone(),
                command: command.clone(),
            })?;
            let env = env
                .iter()
                .map(|(name, value)| schema::EnvVariable::new(name, value))
                .collect();
            schema::McpServer::Stdio(
                schema::McpServerStdio::new(name, path)
                    .args(args.clone())
                    .env(env),
            )
        }
        McpServer::Http { name, url, headers } => {
            let headers = headers
                .iter()
                .map(|(name, value)| schema::HttpHeader::new(name, value))
                .collect();
            schema::McpServer::Http(schema::McpServerHttp::new(name, url).headers(headers))
        }
    })
}

/// Os servidores no formato do v1, os que o agente aceita, e os que ficaram de fora. O v1 não
/// pede o caminho absoluto.
pub fn v1(
    servers: &[McpServer],
    transports: Transports,
) -> (Vec<wire::McpServer>, Vec<McpLeftOut>) {
    let mut sent = Vec::new();
    let mut left_out = Vec::new();
    for server in servers {
        if let Err(reason) = transports.admits(server) {
            left_out.push(reason);
            continue;
        }
        sent.push(match server {
            McpServer::Stdio {
                name,
                command,
                args,
                env,
            } => {
                let env = env
                    .iter()
                    .map(|(name, value)| wire::EnvVariable::new(name, value))
                    .collect();
                wire::McpServer::Stdio(
                    wire::McpServerStdio::new(name, command)
                        .args(args.clone())
                        .env(env),
                )
            }
            McpServer::Http { name, url, headers } => {
                let headers = headers
                    .iter()
                    .map(|(name, value)| wire::HttpHeader::new(name, value))
                    .collect();
                wire::McpServer::Http(wire::McpServerHttp::new(name, url).headers(headers))
            }
        });
    }
    (sent, left_out)
}

/// O caminho absoluto do comando: como está, se já é; a partir do checkout, se tem barra; senão, o
/// primeiro executável com o nome no PATH do servidor e depois no do agente.
fn absolute(command: &str, env: &[(String, String)], lookup: Lookup<'_>) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    if command.contains('/') {
        return Some(lookup.cwd.join(path));
    }
    let own = env
        .iter()
        .rev()
        .find(|(name, _)| name == "PATH")
        .map(|(_, value)| OsStr::new(value.as_str()));
    own.into_iter()
        .chain(lookup.path)
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(command))
        .find(|candidate| executable(candidate))
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}
