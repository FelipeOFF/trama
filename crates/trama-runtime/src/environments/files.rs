//! A gravação dos ambientes pelo CLI (R21, J46): o `trama env add` grava a definição nas settings
//! da instância ou do workspace, o `trama env path` grava o caminho do checkout em `paths` da
//! instância, e o `trama env remove` tira o ambiente dos arquivos, do banco e das credenciais. A
//! senha ou a chave própria de um ambiente ficam cifradas nas credenciais dos ambientes.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_llm::credentials::EnvironmentSecret;

use super::{EnvironmentName, PATHS, SECTION, declared};
use crate::secrets::{self, Workspace};
use crate::settings::{self, SettingsSchema};
use crate::tools::settings_file;
use crate::{Runtime, RuntimeError, SettingsScope};

/// O que o `trama env remove` tirou.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RemovedEnvironment {
    /// Os arquivos de settings de onde o ambiente saiu.
    pub files: Vec<PathBuf>,
    /// Se o banco tinha estado do ambiente.
    pub state: bool,
    /// Se havia credencial guardada do ambiente.
    pub credential: bool,
}

impl Runtime {
    /// Grava o ambiente `name` com a declaração em `environments` das settings da instância, ou
    /// nas do workspace do diretório com `workspace`, e devolve o arquivo. O arquivo novo é
    /// conferido antes da gravação, e um nome que já está no arquivo é recusado.
    pub async fn add_environment(
        &self,
        dir: impl Into<PathBuf>,
        workspace: bool,
        name: &EnvironmentName,
        declaration: Map<String, Value>,
    ) -> Result<PathBuf, RuntimeError> {
        let (scope, file) = self.environment_file(dir, workspace).await?;
        let (owned, target) = (name.clone(), file.clone());
        settings_file::update(file.clone(), move |values| {
            std::future::ready(added(values, &owned, &declaration, scope, &target))
        })
        .await
        .map_err(RuntimeError::Environments)?;
        Ok(file)
    }

    /// Grava em `environments.<nome>.paths` das settings da instância a raiz do workspace do
    /// diretório mapeada para o caminho remoto, no lugar do caminho que o workspace tinha, e
    /// devolve a raiz. Fora de um workspace, ou com um ambiente que as settings do diretório não
    /// declaram, é recusado.
    pub async fn set_environment_path(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
        remote: &str,
    ) -> Result<PathBuf, RuntimeError> {
        let dir = dir.into();
        let (settings, workspace) = self.environment_settings(dir.clone()).await?;
        let Some(workspace) = workspace else {
            return Err(RuntimeError::Environments(format!(
                "{} não está num workspace; grave o caminho do ambiente `{name}` de dentro do \
                 workspace",
                dir.display()
            )));
        };
        if !declared(&settings)
            .iter()
            .any(|declared| declared == name.as_str())
        {
            return Err(RuntimeError::UnknownEnvironment {
                name: name.to_string(),
            });
        }
        if remote.trim().is_empty() {
            return Err(RuntimeError::Environments(
                "o caminho remoto está vazio".to_owned(),
            ));
        }
        let file = self.inner.instance.settings();
        let home = self.inner.home.clone();
        let (owned, remote, at) = (name.clone(), remote.to_owned(), workspace.clone());
        settings_file::update(file.clone(), move |values| {
            std::future::ready(with_path(
                values,
                &owned,
                &at,
                &remote,
                home.as_deref(),
                &file,
            ))
        })
        .await
        .map_err(RuntimeError::Environments)?;
        Ok(workspace.root)
    }

    /// Fecha a conexão com o ambiente `name` e o tira do arquivo do workspace do diretório e do
    /// da instância, com o `paths` de todos os workspaces, o estado dele no banco e a credencial
    /// `env:<nome>`. Um
    /// ambiente que as settings do diretório não declaram é recusado.
    pub async fn remove_environment(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<RemovedEnvironment, RuntimeError> {
        let dir = dir.into();
        self.close_quietly(dir.clone(), name).await;
        let (settings, _) = self.environment_settings(dir).await?;
        if !declared(&settings)
            .iter()
            .any(|declared| declared == name.as_str())
        {
            return Err(RuntimeError::UnknownEnvironment {
                name: name.to_string(),
            });
        }
        let mut files = Vec::new();
        let defining: Vec<PathBuf> = settings
            .files()
            .filter(|(_, _, values)| {
                values
                    .get(SECTION)
                    .and_then(Value::as_object)
                    .is_some_and(|section| section.contains_key(name.as_str()))
            })
            .map(|(_, file, _)| file.to_path_buf())
            .collect();
        for file in defining {
            let owned = name.clone();
            settings_file::update(file.clone(), move |values| {
                std::future::ready(Ok(without(values, &owned)))
            })
            .await
            .map_err(RuntimeError::Environments)?;
            files.push(file);
        }
        let key = name.to_string();
        let state = self
            .inner
            .db
            .run(move |db| db.forget_environment(&key))
            .await?;
        let credential = self
            .inner
            .secrets
            .remove_environment_credential(name)
            .await
            .map_err(|error| RuntimeError::Environments(error.to_string()))?;
        Ok(RemovedEnvironment {
            files,
            state,
            credential,
        })
    }

    /// Guarda a senha ou a chave própria do ambiente `name`, cifrada como as credenciais dos
    /// providers, no lugar da que houver, e fecha a conexão aberta com a credencial anterior. Um ambiente que as settings do diretório não declaram é
    /// recusado.
    pub async fn store_environment_credential(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
        secret: EnvironmentSecret,
    ) -> Result<(), RuntimeError> {
        let dir = dir.into();
        self.require_environment(dir.clone(), name).await?;
        self.inner
            .secrets
            .set_environment_credential(name, secret)
            .await
            .map_err(|error| RuntimeError::Environments(error.to_string()))?;
        self.close_quietly(dir, name).await;
        Ok(())
    }

    /// Apaga a credencial guardada do ambiente `name`, fecha a conexão aberta com ela e diz se
    /// havia uma. Um ambiente que as
    /// settings do diretório não declaram é recusado.
    pub async fn remove_environment_credential(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<bool, RuntimeError> {
        let dir = dir.into();
        self.require_environment(dir.clone(), name).await?;
        let removed = self
            .inner
            .secrets
            .remove_environment_credential(name)
            .await
            .map_err(|error| RuntimeError::Environments(error.to_string()))?;
        self.close_quietly(dir, name).await;
        Ok(removed)
    }

    /// Confere que as settings do diretório declaram o ambiente; um ambiente que elas não
    /// declaram é um erro de uso.
    pub async fn require_environment(
        &self,
        dir: impl Into<PathBuf>,
        name: &EnvironmentName,
    ) -> Result<(), RuntimeError> {
        let (settings, _) = self.environment_settings(dir).await?;
        if declared(&settings)
            .iter()
            .any(|declared| declared == name.as_str())
        {
            Ok(())
        } else {
            Err(RuntimeError::UnknownEnvironment {
                name: name.to_string(),
            })
        }
    }

    /// O arquivo de settings em que o `trama env add` grava: o da instância, ou o do workspace
    /// do diretório com `workspace`.
    async fn environment_file(
        &self,
        dir: impl Into<PathBuf>,
        workspace: bool,
    ) -> Result<(SettingsScope, PathBuf), RuntimeError> {
        if !workspace {
            return Ok((SettingsScope::Instance, self.inner.instance.settings()));
        }
        let dir = dir.into();
        let Some(Workspace { root, .. }) = secrets::workspace(&self.inner.db, &dir).await else {
            return Err(RuntimeError::Environments(format!(
                "{} não está num workspace; sem --workspace, o ambiente vai para as settings da \
                 instância",
                dir.display()
            )));
        };
        let file = self
            .inner
            .settings_files(Some(&root))
            .into_iter()
            .find_map(|(scope, file)| (scope == SettingsScope::Workspace).then_some(file))
            .unwrap_or_default();
        Ok((SettingsScope::Workspace, file))
    }
}

/// O objeto da chave, como está nas settings, criado vazio quando falta; o motivo, quando a chave
/// tem outra coisa.
fn object_at<'a>(
    values: &'a mut Map<String, Value>,
    key: &str,
    at: &str,
    file: &Path,
) -> Result<&'a mut Map<String, Value>, String> {
    let entry = values
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()));
    if entry.is_null() {
        *entry = Value::Object(Map::new());
    }
    entry
        .as_object_mut()
        .ok_or_else(|| format!("`{at}` em {} não é um objeto", file.display()))
}

/// As settings conferidas contra o schema, ou o primeiro problema delas.
fn checked(
    values: Map<String, Value>,
    scope: SettingsScope,
    file: &Path,
) -> Result<Map<String, Value>, String> {
    let schema = SettingsSchema::trama().map_err(|error| error.to_string())?;
    match settings::problems(schema, &values, scope, file)
        .into_iter()
        .next()
    {
        Some(problem) => Err(problem.to_string()),
        None => Ok(values),
    }
}

/// As settings com o ambiente em `environments`, ou por que não.
fn added(
    mut values: Map<String, Value>,
    name: &EnvironmentName,
    declaration: &Map<String, Value>,
    scope: SettingsScope,
    file: &Path,
) -> Result<Map<String, Value>, String> {
    let section = object_at(&mut values, SECTION, SECTION, file)?;
    let defined = section.get(name.as_str()).and_then(Value::as_object);
    if defined.is_some_and(|fields| fields.keys().any(|field| field != PATHS)) {
        return Err(format!(
            "o ambiente `{name}` já está em {}; tire-o antes com `trama env remove {name}`",
            file.display()
        ));
    }
    let entry = object_at(section, name.as_str(), &format!("{SECTION}.{name}"), file)?;
    entry.extend(declaration.clone());
    checked(values, scope, file)
}

/// As settings da instância com o caminho remoto do workspace em `paths` do ambiente, no lugar
/// do que o workspace tinha, pela raiz ou pelo id.
fn with_path(
    mut values: Map<String, Value>,
    name: &EnvironmentName,
    workspace: &Workspace,
    remote: &str,
    home: Option<&Path>,
    file: &Path,
) -> Result<Map<String, Value>, String> {
    let section = object_at(&mut values, SECTION, SECTION, file)?;
    let entry = object_at(section, name.as_str(), &format!("{SECTION}.{name}"), file)?;
    let paths = object_at(entry, PATHS, &format!("{SECTION}.{name}.{PATHS}"), file)?;
    paths.retain(|root, _| !secrets::names_workspace(root, workspace.id, &workspace.root, home));
    paths.insert(workspace.root.display().to_string(), Value::from(remote));
    checked(values, SettingsScope::Instance, file)
}

/// As settings sem o ambiente em `environments`.
fn without(mut values: Map<String, Value>, name: &EnvironmentName) -> Map<String, Value> {
    if let Some(section) = values.get_mut(SECTION).and_then(Value::as_object_mut) {
        section.remove(name.as_str());
    }
    values
}
