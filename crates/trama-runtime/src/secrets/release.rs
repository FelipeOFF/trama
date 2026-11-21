//! A liberação de um segredo para um workspace (I55, I57): o `trama secret allow` acrescenta a
//! raiz do workspace em `secrets.<NOME>.workspaces` das settings da instância, e o `${NOME}` das
//! fontes que chegam com o checkout passa a expandir.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::{SECTION, SecretName, workspace};
use crate::settings::{self, SettingsSchema};
use crate::tools::settings_file;
use crate::{Runtime, RuntimeError, SettingsScope};

/// A chave dos workspaces liberados de um segredo.
const WORKSPACES: &str = "workspaces";

impl Runtime {
    /// Libera o segredo para o workspace do diretório e devolve a raiz dele: a raiz entra em
    /// `secrets.<NOME>.workspaces` das settings da instância, com as outras opções do segredo como
    /// estão. Um segredo já liberado para o workspace, pela raiz ou pelo id, fica como está, e um
    /// diretório fora de um workspace é recusado.
    pub async fn allow_secret(
        &self,
        dir: impl Into<PathBuf>,
        name: &SecretName,
    ) -> Result<PathBuf, RuntimeError> {
        let dir = dir.into();
        let Some(workspace) = workspace(&self.inner.db, &dir).await else {
            return Err(RuntimeError::SecretRelease(format!(
                "{} não está num workspace; libere o segredo {name} de dentro do workspace em que \
                 ele vale",
                dir.display()
            )));
        };
        let secrets = &self.inner.secrets;
        let options = secrets
            .options(name)
            .await
            .map_err(|error| RuntimeError::SecretRelease(error.to_string()))?;
        if options.released_for(workspace.id, &workspace.root, secrets.home()) {
            return Ok(workspace.root);
        }
        let file = self.inner.instance.settings();
        let (name, root) = (name.clone(), workspace.root.display().to_string());
        settings_file::update(file.clone(), move |values| {
            std::future::ready(allowed(values, &name, &root, &file))
        })
        .await
        .map_err(RuntimeError::SecretRelease)?;
        Ok(workspace.root)
    }
}

/// As settings com a raiz entre os workspaces do segredo, conferidas contra o schema.
fn allowed(
    mut values: Map<String, Value>,
    name: &SecretName,
    root: &str,
    file: &Path,
) -> Result<Map<String, Value>, String> {
    let not_object = |key: &str| format!("`{key}` em {} não é um objeto", file.display());
    let secrets = values
        .entry(SECTION)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| not_object(SECTION))?;
    let secret = secrets
        .entry(name.as_str())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| not_object(&format!("{SECTION}.{name}")))?;
    let workspaces = secret
        .entry(WORKSPACES)
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(released) = workspaces {
        released.push(Value::from(root));
    }
    let schema = SettingsSchema::trama().map_err(|error| error.to_string())?;
    match settings::problems(schema, &values, SettingsScope::Instance, file)
        .into_iter()
        .next()
    {
        Some(problem) => Err(problem.to_string()),
        None => Ok(values),
    }
}
