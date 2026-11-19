//! A conferência das settings sem rodar turno (H44): cada arquivo contra o schema e, quando os
//! arquivos valem, as settings mescladas como um turno as leria.

use std::path::{Path, PathBuf};

use serde_json::Value;
use trama_core::WorkspaceId;

use crate::provider_turn::TurnSettings;
use crate::runtime::Inner;
use crate::{MODEL_SETTING, Runtime, RuntimeError, Settings, agents, model, providers};

/// O que a conferência das settings achou.
#[derive(Debug)]
#[non_exhaustive]
pub struct SettingsCheck {
    /// Os arquivos conferidos: o da instância e, num workspace, o dele, existam ou não.
    pub files: Vec<PathBuf>,
    /// Os problemas, na ordem dos arquivos. Cada um diz a chave e, quando ela vem de um arquivo
    /// que o schema recusa, o arquivo.
    pub problems: Vec<RuntimeError>,
}

impl Runtime {
    /// Confere as settings da instância e as do workspace, quando há um, sem rodar turno.
    ///
    /// Cada arquivo é conferido contra o schema, com todos os problemas dele. Quando os arquivos
    /// valem, as settings mescladas são lidas como um turno as leria: as do turno, o modelo, cada
    /// provider e cada agente declarado. Um arquivo que não pôde ser lido é um erro.
    pub async fn check_settings(
        &self,
        workspace: Option<WorkspaceId>,
    ) -> Result<SettingsCheck, RuntimeError> {
        let root = match workspace {
            Some(workspace) => {
                self.inner
                    .db
                    .run(move |db| db.workspace_root(workspace))
                    .await?
            }
            None => None,
        };
        check(&self.inner, root.as_deref()).await
    }
}

async fn check(inner: &Inner, root: Option<&Path>) -> Result<SettingsCheck, RuntimeError> {
    let files = inner.settings_files(root);
    let mut problems = Vec::new();
    for (scope, file) in &files {
        let found = Settings::check_file(file, *scope)?;
        problems.extend(found.into_iter().map(RuntimeError::from));
    }
    if problems.is_empty() {
        let settings = inner.settings(root)?;
        problems = read(inner, &settings).await?;
    }
    Ok(SettingsCheck {
        files: files.into_iter().map(|(_, file)| file).collect(),
        problems,
    })
}

/// Os problemas das settings mescladas, lidas como um turno as leria.
async fn read(inner: &Inner, settings: &Settings) -> Result<Vec<RuntimeError>, RuntimeError> {
    let mut found = Vec::new();
    keep(
        &mut found,
        TurnSettings::read(settings).map(drop).map_err(Into::into),
    )?;
    if settings.get::<Value>(MODEL_SETTING)?.is_some() {
        let chosen = model::choose(&inner.providers, settings, None, None).await;
        keep(&mut found, chosen.map(drop))?;
    }
    for id in settings.keys(providers::SECTION) {
        keep(&mut found, inner.providers.build(&id, settings).map(drop))?;
    }
    for id in settings.keys(agents::SECTION) {
        let declared = agents::declared(settings, &id);
        keep(&mut found, declared.map(drop).map_err(Into::into))?;
    }
    Ok(found)
}

/// Guarda o erro de uso como um problema, uma vez só; outro erro para a conferência.
fn keep(
    found: &mut Vec<RuntimeError>,
    result: Result<(), RuntimeError>,
) -> Result<(), RuntimeError> {
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.is_usage() => {
            let message = error.to_string();
            if !found.iter().any(|problem| problem.to_string() == message) {
                found.push(error);
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}
