//! O `trama mcp list|add|remove|test` (I44): os servidores MCP que um turno no diretório atual
//! usaria, a gravação de um servidor nas settings da instância ou do workspace e a conexão de
//! teste, que lista as tools. A lista mostra os nomes das variáveis e dos headers, nunca os
//! valores, e o endereço sem os valores do cofre.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use trama_runtime::{Instance, McpEndpoint, McpList, McpServer, McpTest, Runtime, RuntimeError};

use crate::args::{McpAddArgs, McpArgs, McpCommand};
use crate::output;

/// Por que o comando não terminou.
#[derive(Debug, thiserror::Error)]
enum McpError {
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("{0}")]
    Usage(String),
}

impl McpError {
    const fn status(&self) -> u8 {
        match self {
            Self::Usage(_) => output::USAGE,
            Self::Runtime(error) if error.is_usage() => output::USAGE,
            Self::CurrentDir(_) | Self::Runtime(_) => output::FAILED,
        }
    }
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: McpArgs) -> u8 {
    let ran = match args.command {
        McpCommand::List { json } => list(json).await,
        McpCommand::Add(add) => added(add).await,
        McpCommand::Remove { name, workspace } => removed(&name, workspace).await,
        McpCommand::Test { name } => tested(&name).await,
    };
    match ran {
        Ok(status) => status,
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            error.status()
        }
    }
}

async fn runtime() -> Result<(Runtime, PathBuf), McpError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(McpError::CurrentDir)?;
    Ok((runtime, dir))
}

async fn list(json: bool) -> Result<u8, McpError> {
    let (runtime, dir) = runtime().await?;
    let list = runtime.mcp_servers(dir).await?;
    warn(&list);
    let redact = |text: String| runtime.secrets().redact(&text);
    let shown = if json {
        format!("{}\n", list_json(&list.servers, &redact))
    } else {
        list_text(&list.servers, &redact)
    };
    print(&shown);
    Ok(output::COMPLETED)
}

/// Os avisos da lista no stderr.
fn warn(list: &McpList) {
    let mut err = io::stderr().lock();
    if !list.enabled {
        let _ = writeln!(
            err,
            "aviso: a `mcp.enabled` desligada não deixa nenhum servidor conectar"
        );
    }
    for problem in &list.problems {
        let _ = writeln!(err, "aviso: {problem}");
    }
}

fn print(text: &str) {
    let mut out = io::stdout().lock();
    // Um stdout fechado, como num pipe, não muda o desfecho.
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

/// Uma linha por servidor, com o nome, o transporte, o endereço e o arquivo de onde ele vem, e
/// uma linha recuada com os outros nomes do mesmo endpoint.
fn list_text(servers: &[McpServer], redact: &dyn Fn(String) -> String) -> String {
    let mut text = String::new();
    for server in servers {
        let (transport, endpoint) = describe(&server.endpoint);
        let endpoint = redact(endpoint);
        let _ = writeln!(
            text,
            "{}\t{transport}\t{endpoint}\t{}",
            server.name,
            server.origin.file().display()
        );
        if !server.aliases.is_empty() {
            let _ = writeln!(text, "\ttambém: {}", server.aliases.join(", "));
        }
    }
    text
}

/// O transporte e o endereço, sem os valores dos headers nem do ambiente, que podem ter
/// segredos. Um `${NOME}` já vem expandido no endereço, e quem mostra tira dele os valores do
/// cofre.
fn describe(endpoint: &McpEndpoint) -> (&'static str, String) {
    match endpoint {
        McpEndpoint::Stdio { command, args, .. } => {
            let mut line = command.clone();
            for arg in args {
                line.push(' ');
                line.push_str(arg);
            }
            ("stdio", line)
        }
        McpEndpoint::Http { url, .. } => ("http", url.clone()),
    }
}

fn list_json(servers: &[McpServer], redact: &dyn Fn(String) -> String) -> Value {
    Value::Array(
        servers
            .iter()
            .map(|server| {
                let (transport, endpoint) = describe(&server.endpoint);
                let endpoint = redact(endpoint);
                let (env, headers): (Vec<&String>, Vec<&String>) = match &server.endpoint {
                    McpEndpoint::Stdio { env, .. } => (env.keys().collect(), Vec::new()),
                    McpEndpoint::Http { headers, .. } => (Vec::new(), headers.keys().collect()),
                };
                json!({
                    "name": server.name,
                    "transport": transport,
                    "endpoint": endpoint,
                    "origin": server.origin.as_str(),
                    "file": server.origin.file().display().to_string(),
                    "aliases": server.aliases,
                    "env": env,
                    "headers": headers,
                })
            })
            .collect(),
    )
}

async fn added(args: McpAddArgs) -> Result<u8, McpError> {
    let declaration = declaration(&args)?;
    let (runtime, dir) = runtime().await?;
    let file = runtime
        .add_mcp_server(dir, args.workspace, &args.name, declaration)
        .await?;
    print(&format!(
        "ok: o servidor MCP `{}` está em {}\n",
        args.name,
        file.display()
    ));
    Ok(output::COMPLETED)
}

/// A declaração do servidor: http com o `--url` e os headers, ou stdio com o comando, os
/// argumentos e o ambiente.
fn declaration(args: &McpAddArgs) -> Result<Value, McpError> {
    let mut declaration = Map::new();
    if let Some(url) = &args.url {
        declaration.insert("type".to_owned(), json!("http"));
        declaration.insert("url".to_owned(), json!(url));
        let headers = pairs(&args.headers, ':', "o header", "`Nome: valor`")?;
        if !headers.is_empty() {
            declaration.insert("headers".to_owned(), Value::Object(headers));
        }
    } else if let Some((command, rest)) = args.command.split_first() {
        declaration.insert("command".to_owned(), json!(command));
        if !rest.is_empty() {
            declaration.insert("args".to_owned(), json!(rest));
        }
    }
    let env = pairs(&args.env, '=', "a variável", "`NOME=valor`")?;
    if !env.is_empty() {
        declaration.insert("env".to_owned(), Value::Object(env));
    }
    Ok(Value::Object(declaration))
}

/// Os pares `nome<separador>valor`, com os espaços das pontas tirados.
fn pairs(
    items: &[String],
    separator: char,
    what: &str,
    form: &str,
) -> Result<Map<String, Value>, McpError> {
    items
        .iter()
        .map(|item| {
            item.split_once(separator)
                .map(|(name, value)| (name.trim().to_owned(), json!(value.trim())))
                .filter(|(name, _)| !name.is_empty())
                .ok_or_else(|| McpError::Usage(format!("{what} `{item}` precisa ser {form}")))
        })
        .collect()
}

async fn removed(name: &str, workspace: bool) -> Result<u8, McpError> {
    let (runtime, dir) = runtime().await?;
    let file = runtime.remove_mcp_server(dir, workspace, name).await?;
    print(&format!(
        "ok: o servidor MCP `{name}` saiu de {}\n",
        file.display()
    ));
    Ok(output::COMPLETED)
}

async fn tested(name: &str) -> Result<u8, McpError> {
    let (runtime, dir) = runtime().await?;
    match runtime.test_mcp_server(dir, name).await? {
        McpTest::Connected { tools } => {
            let _ = writeln!(
                io::stderr(),
                "ok: o servidor MCP `{name}` conectou; tools: {}",
                tools.len()
            );
            let mut listed = tools.join("\n");
            if !listed.is_empty() {
                listed.push('\n');
            }
            print(&listed);
            Ok(output::COMPLETED)
        }
        McpTest::Unavailable { reason } => {
            let _ = writeln!(
                io::stderr(),
                "erro: o servidor MCP `{name}` não conectou: {reason}"
            );
            Ok(output::FAILED)
        }
    }
}
