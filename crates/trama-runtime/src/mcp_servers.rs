//! Os servidores MCP pelo CLI (I44): a gravação de um servidor em `mcp.servers` das settings da
//! instância ou do workspace e a conexão de teste, que lista as tools.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_mcp::{ServerState, Servers};

use crate::mcp::{self, McpSettings, SECTION};
use crate::settings::{self, SettingsSchema};
use crate::tools::settings_file;
use crate::{Runtime, RuntimeError, SettingsScope};

/// O desfecho da conexão de teste com um servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpTest {
    /// O servidor conectou e listou estas tools, pelo id que o modelo cita.
    Connected { tools: Vec<String> },
    /// O servidor ficou indisponível, com o motivo.
    Unavailable { reason: String },
}

impl Runtime {
    /// Grava o servidor `name` com a declaração em `mcp.servers` das settings da instância, ou
    /// nas do workspace do diretório com `workspace`, e devolve o arquivo. A declaração e o
    /// arquivo novo são conferidos antes da gravação, e um nome que já está no arquivo é recusado.
    pub async fn add_mcp_server(
        &self,
        dir: impl Into<PathBuf>,
        workspace: bool,
        name: &str,
        declaration: Value,
    ) -> Result<PathBuf, RuntimeError> {
        mcp::endpoint(name, &declaration).map_err(|refusal| {
            RuntimeError::McpServers(format!("o servidor MCP `{name}` não vale: {refusal}"))
        })?;
        let (scope, file) = self.mcp_settings_file(dir, workspace).await?;
        let (owned, target) = (name.to_owned(), file.clone());
        settings_file::update(file.clone(), move |values| {
            std::future::ready(added(values, &owned, &declaration, scope, &target))
        })
        .await
        .map_err(RuntimeError::McpServers)?;
        Ok(file)
    }

    /// Tira o servidor `name` de `mcp.servers` das settings da instância, ou das do workspace do
    /// diretório com `workspace`, e devolve o arquivo. Um servidor que não está no arquivo é
    /// recusado, com a fonte de onde ele vem quando vem de outra.
    pub async fn remove_mcp_server(
        &self,
        dir: impl Into<PathBuf>,
        workspace: bool,
        name: &str,
    ) -> Result<PathBuf, RuntimeError> {
        let dir = dir.into();
        let (_, file) = self.mcp_settings_file(dir.clone(), workspace).await?;
        let (owned, target) = (name.to_owned(), file.clone());
        let removed = settings_file::update(file.clone(), move |values| {
            std::future::ready(removed(values, &owned, &target))
        })
        .await;
        match removed {
            Ok(_) => Ok(file),
            Err(message) => {
                let list = self.mcp_servers(dir).await?;
                let source = list.named(name).map(|server| server.origin.file().clone());
                Err(RuntimeError::McpServers(match source {
                    Some(source) if source != file => format!(
                        "{message}; ele vem de {}, que o `trama mcp` não muda",
                        source.display()
                    ),
                    _ => message,
                }))
            }
        }
    }

    /// Conecta ao servidor `name`, ou a um com este nome entre os do mesmo endpoint, como um turno
    /// num checkout deste diretório, e lista as tools dele, valendo ou não o `mcp.enabled`.
    pub async fn test_mcp_server(
        &self,
        dir: impl Into<PathBuf>,
        name: &str,
    ) -> Result<McpTest, RuntimeError> {
        let dir = dir.into();
        let (settings, checkout) = self.checkout_settings(dir.clone()).await?;
        let read = McpSettings::read(&settings)?;
        let expansion = mcp::Expansion::of(&self.inner, checkout.as_deref()).await;
        let list = read
            .resolve(&expansion, self.inner.home.as_deref(), checkout.as_deref())
            .await;
        let server = list
            .named(name)
            .ok_or_else(|| RuntimeError::UnknownMcpServer {
                name: name.to_owned(),
            })?;
        let root = checkout.unwrap_or(dir);
        let servers = Servers::new(mcp::launch(&self.inner, &root));
        servers.reconcile(vec![mcp::config(server)], read.timeouts);
        let settled = servers.settled().await.into_iter().next();
        Ok(match settled {
            Some((_, ServerState::Ready(connection))) => McpTest::Connected {
                tools: connection
                    .tools
                    .iter()
                    .map(|tool| tool.id.clone())
                    .collect(),
            },
            Some((_, ServerState::Failed(reason))) => McpTest::Unavailable { reason },
            _ => McpTest::Unavailable {
                reason: "it did not connect".to_owned(),
            },
        })
    }

    /// O arquivo de settings em que o `trama mcp` grava: o da instância, ou o do workspace do
    /// diretório com `workspace`.
    async fn mcp_settings_file(
        &self,
        dir: impl Into<PathBuf>,
        workspace: bool,
    ) -> Result<(SettingsScope, PathBuf), RuntimeError> {
        if !workspace {
            return Ok((SettingsScope::Instance, self.inner.instance.settings()));
        }
        let Some(opened) = self.existing_workspace(dir).await? else {
            return Err(RuntimeError::McpServers(
                "o diretório atual não está num workspace; sem --workspace, o servidor vai para \
                 as settings da instância"
                    .to_owned(),
            ));
        };
        let workspace = opened.workspace.id;
        let root = self
            .inner
            .db
            .run(move |db| db.workspace_root(workspace))
            .await?
            .unwrap_or(opened.checkout.root);
        let file = self
            .inner
            .settings_files(Some(&root))
            .into_iter()
            .find_map(|(scope, file)| (scope == SettingsScope::Workspace).then_some(file))
            .unwrap_or_default();
        Ok((SettingsScope::Workspace, file))
    }
}

/// As settings com o servidor em `mcp.servers`, conferidas contra o schema, ou por que não.
fn added(
    mut values: Map<String, Value>,
    name: &str,
    declaration: &Value,
    scope: SettingsScope,
    file: &Path,
) -> Result<Map<String, Value>, String> {
    let mut section = taken(&mut values, SECTION);
    let mut servers = taken(&mut section, "servers");
    if servers.contains_key(name) {
        return Err(format!(
            "o servidor MCP `{name}` já está em {}; tire-o antes com `trama mcp remove {name}`",
            file.display()
        ));
    }
    servers.insert(name.to_owned(), declaration.clone());
    section.insert("servers".to_owned(), Value::Object(servers));
    values.insert(SECTION.to_owned(), Value::Object(section));
    let schema = SettingsSchema::trama().map_err(|error| error.to_string())?;
    match settings::problems(schema, &values, scope, file)
        .into_iter()
        .next()
    {
        Some(problem) => Err(problem.to_string()),
        None => Ok(values),
    }
}

/// O objeto da chave, tirado das settings; vazio quando a chave falta ou não é um objeto.
fn taken(values: &mut Map<String, Value>, key: &str) -> Map<String, Value> {
    match values.remove(key) {
        Some(Value::Object(inner)) => inner,
        _ => Map::new(),
    }
}

/// As settings sem o servidor em `mcp.servers`, ou por que não.
fn removed(
    mut values: Map<String, Value>,
    name: &str,
    file: &Path,
) -> Result<Map<String, Value>, String> {
    let removed = values
        .get_mut(SECTION)
        .and_then(Value::as_object_mut)
        .and_then(|section| section.get_mut("servers"))
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(name));
    match removed {
        Some(_) => Ok(values),
        None => Err(format!(
            "não há servidor MCP `{name}` em {}",
            file.display()
        )),
    }
}
