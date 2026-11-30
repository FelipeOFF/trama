//! A conferência das settings sem rodar turno (H44): cada arquivo contra o schema e, quando os
//! arquivos valem, as settings mescladas como um turno as leria.

use std::path::{Path, PathBuf};

use serde_json::Value;
use trama_core::WorkspaceId;

use crate::mcp::McpSettings;
use crate::provider_turn::TurnSettings;
use crate::runtime::Inner;
use crate::secrets::Workspace;
use crate::{
    MODEL_SETTING, Runtime, RuntimeError, Settings, SettingsError, SkillProblem, agents,
    environments, hooks, model, providers, skills,
};

/// O que a conferência das settings achou.
#[derive(Debug)]
#[non_exhaustive]
pub struct SettingsCheck {
    /// Os arquivos conferidos: o da instância e, num workspace, o dele, existam ou não.
    pub files: Vec<PathBuf>,
    /// Os problemas, na ordem dos arquivos. Cada um diz a chave e, quando ela vem de um arquivo
    /// que o schema recusa, o arquivo.
    pub problems: Vec<RuntimeError>,
    /// O que vale e merece aviso, como um hook de um tipo que o Trama ainda não roda.
    pub warnings: Vec<String>,
    /// O que está errado nas pastas de skills e nos `SKILL.md` do workspace, conferido só quando
    /// as settings valem. Não impede as settings de valer.
    pub skill_problems: Vec<SkillProblem>,
}

impl Runtime {
    /// Confere as settings da instância e as do workspace, quando há um, sem rodar turno.
    ///
    /// Cada arquivo é conferido contra o schema, com todos os problemas dele. Quando os arquivos
    /// valem, as settings mescladas são lidas como um turno as leria: as do turno, o modelo, cada
    /// provider, cada agente declarado e cada ambiente. Com as settings valendo, as skills pessoais
    /// e as da raiz e dos repositórios do workspace são lidas, e o que está errado nelas vira um
    /// aviso, como os hooks dos arquivos do Claude Code dessas raízes, que não passam pelo schema
    /// do Trama, um ambiente `wsl` fora do Windows e um `${NOME}` do `env` de um ambiente que ficou
    /// vazio. Um arquivo de settings do Trama que não pôde ser lido é um erro.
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
        let mut check = check(&self.inner, root.as_deref()).await?;
        if check.problems.is_empty() {
            let settings = self.inner.settings(root.as_deref())?;
            check.skill_problems = skills::problems(&self.inner, &settings, workspace).await?;
            check
                .warnings
                .extend(hooks::check_claude(&self.inner, &settings, workspace).await?);
            check
                .warnings
                .extend(mcp_warnings(&self.inner, &settings, workspace).await?);
            let place = workspace.zip(root).map(|(id, root)| Workspace { id, root });
            let found = environments::environments(&self.inner, &settings, place.as_ref()).await?;
            check.warnings.extend(found.warnings);
        }
        Ok(check)
    }
}

/// O que fica de fora dos servidores MCP em cada checkout do workspace, a raiz e os
/// repositórios, ou só nas fontes pessoais fora de um workspace. Cada aviso aparece uma vez.
async fn mcp_warnings(
    inner: &Inner,
    settings: &Settings,
    workspace: Option<WorkspaceId>,
) -> Result<Vec<String>, RuntimeError> {
    let mcp = McpSettings::read(settings)?;
    let roots = skills::workspace_roots(inner, workspace).await?;
    let checkouts: Vec<Option<&Path>> = if roots.is_empty() {
        vec![None]
    } else {
        roots.iter().map(|root| Some(root.as_path())).collect()
    };
    let mut warnings: Vec<String> = Vec::new();
    for checkout in checkouts {
        let list = mcp.resolve(inner, checkout).await;
        for problem in list.problems {
            if !warnings.contains(&problem) {
                warnings.push(problem);
            }
        }
    }
    Ok(warnings)
}

/// A conferência dos arquivos de settings da instância e do workspace nesta raiz.
pub async fn check(inner: &Inner, root: Option<&Path>) -> Result<SettingsCheck, RuntimeError> {
    let files = inner.settings_files(root);
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    for (scope, file) in &files {
        let found = Settings::check_file(file, *scope)?;
        problems.extend(found.into_iter().map(RuntimeError::from));
    }
    if problems.is_empty() {
        let settings = inner.settings(root)?;
        problems = merged(inner, &settings).await?;
        warnings = hooks::check(&settings).1;
    }
    Ok(SettingsCheck {
        files: files.into_iter().map(|(_, file)| file).collect(),
        problems,
        warnings,
        skill_problems: Vec::new(),
    })
}

/// Os problemas das settings mescladas, lidas como um turno as leria. Os erros dos leitores,
/// que apontam só a chave, ganham o arquivo da camada que a definiu.
pub async fn merged(inner: &Inner, settings: &Settings) -> Result<Vec<RuntimeError>, RuntimeError> {
    let mut found = Vec::new();
    keep(
        &mut found,
        TurnSettings::read(settings)
            .map(drop)
            .map_err(|error| with_origin(settings, RuntimeError::from(error))),
    )?;
    if settings.get::<Value>(MODEL_SETTING)?.is_some() {
        let chosen = model::choose(&inner.providers, settings, None, None).await;
        keep(
            &mut found,
            chosen
                .map(drop)
                .map_err(|error| with_origin(settings, error)),
        )?;
    }
    for id in settings.keys(providers::SECTION) {
        keep(
            &mut found,
            inner
                .providers
                .build(&id, settings)
                .map(drop)
                .map_err(|error| with_origin_at(settings, &[providers::SECTION, &id], error)),
        )?;
    }
    keep(
        &mut found,
        crate::subagent_profiles::Profiles::read(settings)
            .map(drop)
            .map_err(RuntimeError::from),
    )?;
    found.extend(hooks::check(settings).0.into_iter().map(RuntimeError::from));
    found.extend(
        environments::problems(settings)
            .into_iter()
            .map(RuntimeError::from),
    );
    for id in settings.keys(agents::SECTION) {
        let declared = agents::declared(settings, &id);
        keep(
            &mut found,
            declared.map(drop).map_err(|error| {
                with_origin_at(settings, &[agents::SECTION, &id], RuntimeError::from(error))
            }),
        )?;
    }
    Ok(found)
}

/// O erro de uso com o arquivo da camada que definiu a chave, quando o leitor não o apontou.
fn with_origin(settings: &Settings, error: RuntimeError) -> RuntimeError {
    let owned = match &error {
        RuntimeError::Settings(SettingsError::Invalid {
            key, file: None, ..
        }) => key.split('.').map(str::to_owned).collect::<Vec<String>>(),
        _ => return error,
    };
    let path: Vec<&str> = owned.iter().map(String::as_str).collect();
    with_origin_at(settings, &path, error)
}

/// O [`with_origin`] com o caminho da chave dado, para um id que pode ter ponto.
fn with_origin_at(settings: &Settings, path: &[&str], error: RuntimeError) -> RuntimeError {
    match error {
        RuntimeError::Settings(SettingsError::Invalid {
            key,
            file: None,
            message,
        }) => SettingsError::Invalid {
            key,
            file: settings.origin(path).map(Path::to_path_buf),
            message,
        }
        .into(),
        other => other,
    }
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
