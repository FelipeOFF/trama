//! A conferência antes do turno (R07, R20, J06, J27): para cada ambiente citado no prompt, a
//! chave do host aceita, lida numa conexão sem autenticação fora da mestra, a conexão, o
//! `trama-remote` certo, o caminho do checkout remoto do workspace e, com git, o remote e o HEAD
//! de cada repositório. Uma falha recusa o turno antes de ele abrir; branch ou commit diferentes
//! do local viram uma linha de divergência, e um repositório ausente do lado de lá, um aviso.
//!
//! Nada aqui faz fetch nem muda refs: o `git/status` do `trama-remote` e o git local só leem.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use trama_core::CheckoutId;
use trama_environments::Auth;
use trama_remote_protocol::{GitStatusParams, GitStatusResult, RepositoryStatus, method};
use trama_tools::git::Repository;

use super::{Connection, Environment, EnvironmentName, Location, TurnEnvironment};
use crate::{Runtime, RuntimeError, Settings};

/// Quantos caracteres do commit a linha de divergência mostra.
const SHORT_COMMIT: usize = 7;

/// O que a conferência dos ambientes de um turno viu, sem falha.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Preflight {
    /// As linhas de divergência de branch ou commit (J27), uma por repositório, como
    /// "@vps está em main@abc1234; o local está em feat/x@def5678".
    pub divergences: Vec<String>,
    /// Os avisos: o repositório que falta do lado de lá, o ambiente de login que caiu no da
    /// sessão e a reconexão.
    pub warnings: Vec<String>,
}

impl Preflight {
    /// As linhas que o turno mostra: as divergências e depois os avisos.
    pub fn notices(&self) -> impl Iterator<Item = &String> {
        self.divergences.iter().chain(&self.warnings)
    }
}

/// Um repositório do workspace: o caminho relativo à raiz do workspace, que é o mesmo dentro do
/// checkout remoto, e a pasta dele no checkout local.
struct Local {
    relative: String,
    dir: PathBuf,
}

impl Runtime {
    /// Confere os ambientes citados por um turno no checkout, antes de ele abrir. O
    /// `@localmachine` não tem o que conferir, e um turno sem ambiente citado não conecta a nada.
    pub(crate) async fn preflight(
        &self,
        checkout: CheckoutId,
        root: &Path,
        cited: &[TurnEnvironment],
    ) -> Result<Preflight, RuntimeError> {
        let mut seen = Preflight::default();
        let names: Vec<&EnvironmentName> = cited
            .iter()
            .filter_map(|environment| match environment {
                TurnEnvironment::Named(name) => Some(name),
                TurnEnvironment::Local => None,
            })
            .collect();
        if names.is_empty() {
            return Ok(seen);
        }
        // As settings, os ambientes, com o cofre, e os repositórios do checkout são lidos uma vez
        // para todos os citados.
        let (settings, workspace) = self.environment_settings(root.to_path_buf()).await?;
        let found = super::environments(&self.inner, &settings, workspace.as_ref()).await?;
        let locals = self.local_repositories(checkout).await?;
        for name in names {
            let environment =
                found
                    .named(name.as_str())
                    .ok_or_else(|| RuntimeError::UnknownEnvironment {
                        name: name.to_string(),
                    })?;
            self.check_host_key(environment).await?;
            self.check_connected(&settings, environment, &locals, &mut seen)
                .await?;
        }
        Ok(seen)
    }

    /// A conferência do `trama env test` num workspace, depois da chave: a conexão, o caminho do
    /// checkout remoto, o remote e o HEAD, com os avisos do `trama run`.
    pub(super) async fn checkout_check(
        &self,
        checkout: CheckoutId,
        root: &Path,
        name: &EnvironmentName,
    ) -> Result<(Arc<Connection>, Preflight), RuntimeError> {
        let (settings, environment) = self.declared_environment(root.to_path_buf(), name).await?;
        let locals = self.local_repositories(checkout).await?;
        let mut seen = Preflight::default();
        let connection = self
            .check_connected(&settings, &environment, &locals, &mut seen)
            .await?;
        Ok((connection, seen))
    }

    /// Conecta ao ambiente, com o `trama-remote` certo, e confere o checkout remoto.
    async fn check_connected(
        &self,
        settings: &Settings,
        environment: &Environment,
        locals: &[Local],
        seen: &mut Preflight,
    ) -> Result<Arc<Connection>, RuntimeError> {
        let name = &environment.name;
        let connection = self
            .connection_for(settings, environment, relatives(locals))
            .await?;
        if let Some(warning) = connection.initialized().await.warning {
            seen.warnings.push(login_warning(name, &warning));
        }
        let Some(path) = environment.path.as_deref() else {
            return Err(missing_path(name));
        };
        let checked = self
            .check_checkout(&connection, name, path, locals, seen)
            .await;
        seen.warnings.extend(connection.take_notices());
        checked.map(|()| connection)
    }

    /// A chave que o host mostra agora, numa conexão sem autenticação fora da mestra, contra a
    /// aceita: uma conexão multiplexada não confere a chave de novo. Nada é aceito aqui.
    async fn check_host_key(&self, environment: &Environment) -> Result<(), RuntimeError> {
        if !matches!(environment.location, Location::Ssh { .. }) {
            return Ok(());
        }
        let name = environment.name.to_string();
        let Some(accepted) = environment
            .host_key
            .as_deref()
            .and_then(trama_environments::HostKey::from_line)
        else {
            return Err(trama_environments::Error::HostKeyNotAccepted { name }.into());
        };
        let shown = self
            .transport(environment, Auth::Default)?
            .scan_host_key()
            .await?;
        if shown != accepted {
            return Err(trama_environments::Error::HostKeyChanged { name }.into());
        }
        Ok(())
    }

    /// Os caminhos relativos dos repositórios que um turno no checkout enxerga, fora o da raiz,
    /// como o `initialize` os leva.
    pub(super) async fn repository_paths(
        &self,
        checkout: CheckoutId,
    ) -> Result<Vec<String>, RuntimeError> {
        Ok(relatives(&self.local_repositories(checkout).await?))
    }

    /// Os repositórios do workspace que um turno no checkout enxerga, com a pasta de cada um no
    /// checkout local: no checkout de um repositório, a própria raiz dele.
    async fn local_repositories(&self, checkout: CheckoutId) -> Result<Vec<Local>, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let own = db.checkout(checkout)?.repository_id;
                let scope = db.checkout_scope(checkout)?;
                Ok(scope
                    .repositories
                    .into_iter()
                    .map(|listed| Local {
                        relative: listed.repository.path.to_string_lossy().into_owned(),
                        dir: if Some(listed.repository.id) == own {
                            scope.root.clone()
                        } else {
                            scope.root.join(&listed.repository.path)
                        },
                    })
                    .collect())
            })
            .await
    }

    /// O caminho do checkout remoto e, com git, o remote e o HEAD de cada repositório.
    async fn check_checkout(
        &self,
        connection: &Connection,
        name: &EnvironmentName,
        path: &str,
        locals: &[Local],
        seen: &mut Preflight,
    ) -> Result<(), RuntimeError> {
        let mut asked = vec![String::new()];
        asked.extend(relatives(locals));
        let status: GitStatusResult = connection
            .call(
                method::GIT_STATUS,
                GitStatusParams {
                    repositories: asked,
                },
            )
            .await?;
        let found = |relative: &str| {
            status
                .repositories
                .iter()
                .find(|repository| repository.path == relative)
        };
        if !found("").is_some_and(|root| root.exists) {
            return Err(check_failed(
                name,
                format!("o caminho `{path}` do checkout do workspace não existe no ambiente"),
            ));
        }
        let env = self.local_git_env();
        for local in locals {
            let mine = trama_tools::git::repository(&local.dir, &env).await;
            let theirs = found(&local.relative);
            compare(name, path, local, &mine, theirs, seen)?;
        }
        Ok(())
    }

    /// As variáveis do processo para o git local, sem as `GIT_*`: uma `GIT_DIR` ou
    /// `GIT_WORK_TREE` exportada apontaria a leitura para outro repositório, como já se isola no
    /// `trama-sync`.
    fn local_git_env(&self) -> Vec<(OsString, OsString)> {
        self.inner
            .env_vars
            .list()
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .filter(|(name, _): &(OsString, OsString)| {
                !name.as_encoded_bytes().starts_with(b"GIT_")
            })
            .collect()
    }
}

/// O repositório local contra o mesmo caminho do lado de lá.
fn compare(
    name: &EnvironmentName,
    path: &str,
    local: &Local,
    mine: &Repository,
    theirs: Option<&RepositoryStatus>,
    seen: &mut Preflight,
) -> Result<(), RuntimeError> {
    let Some(theirs) = theirs.and_then(|status| status.git.as_ref().filter(|_| status.exists))
    else {
        // Só um sub-repositório pode faltar do lado de lá (J27): o checkout remoto sem o git do
        // repositório da raiz é outro lugar, como a pasta pai do checkout.
        if local.relative.is_empty() {
            return Err(check_failed(
                name,
                format!(
                    "o {} não tem git em @{name} ({path}), e o local tem o remote {}",
                    label(&local.relative),
                    shown_url(mine.remote_url.as_deref())
                ),
            ));
        }
        seen.warnings.push(format!(
            "o {} não está em @{name} ({}); as tools de lá não o alcançam",
            label(&local.relative),
            remote_dir(path, &local.relative)
        ));
        return Ok(());
    };
    let same_remote = mine.remote_url.as_deref().map(normalized_url)
        == theirs.remote_url.as_deref().map(normalized_url);
    if !same_remote {
        return Err(check_failed(
            name,
            format!(
                "o remote do {} é {} lá e {} no local",
                label(&local.relative),
                shown_url(theirs.remote_url.as_deref()),
                shown_url(mine.remote_url.as_deref())
            ),
        ));
    }
    let Some(head) = theirs.head.as_deref() else {
        return Err(check_failed(
            name,
            format!(
                "o HEAD do {} lá ({}) não resolve para um commit",
                label(&local.relative),
                remote_dir(path, &local.relative)
            ),
        ));
    };
    let Some(local_head) = mine.head.as_deref() else {
        return Ok(());
    };
    if head != local_head || theirs.branch != mine.branch {
        let suffix = if local.relative.is_empty() {
            String::new()
        } else {
            format!(" ({})", label(&local.relative))
        };
        seen.divergences.push(format!(
            "@{name} está em {}; o local está em {}{suffix}",
            position(theirs.branch.as_deref(), head),
            position(mine.branch.as_deref(), local_head)
        ));
    }
    Ok(())
}

/// Os caminhos relativos dos repositórios, sem o da raiz.
fn relatives(locals: &[Local]) -> Vec<String> {
    locals
        .iter()
        .map(|local| local.relative.clone())
        .filter(|relative| !relative.is_empty())
        .collect()
}

/// O erro do ambiente sem o caminho do checkout do workspace.
pub(super) fn missing_path(name: &EnvironmentName) -> RuntimeError {
    check_failed(
        name,
        format!(
            "o workspace não tem caminho no ambiente; rode `trama env path {name} <caminho>` com o \
             caminho do checkout do workspace lá"
        ),
    )
}

/// O erro de uma conferência que falhou, com o ambiente.
fn check_failed(name: &EnvironmentName, reason: String) -> RuntimeError {
    RuntimeError::EnvironmentCheck {
        name: name.to_string(),
        reason,
    }
}

/// O aviso do ambiente de login que caiu no da sessão, com o nome do ambiente.
pub(super) fn login_warning(name: &EnvironmentName, warning: &str) -> String {
    format!("no ambiente `{name}`, {warning}")
}

/// Como o repositório é chamado nas mensagens.
fn label(relative: &str) -> String {
    if relative.is_empty() {
        "repositório da raiz do workspace".to_owned()
    } else {
        format!("repositório `{relative}`")
    }
}

/// A pasta do repositório dentro do checkout remoto.
fn remote_dir(path: &str, relative: &str) -> String {
    if relative.is_empty() {
        path.to_owned()
    } else {
        format!("{}/{relative}", path.trim_end_matches('/'))
    }
}

/// A URL do remote como as mensagens a mostram, sem o `usuário:senha@`, que pode ser um token.
fn shown_url(url: Option<&str>) -> String {
    url.map_or_else(
        || "(nenhum remote)".to_owned(),
        |url| crate::tools::trama_settings::without_userinfo(url.to_owned()),
    )
}

/// A branch e o commit curto, ou só o commit num HEAD destacado.
fn position(branch: Option<&str>, head: &str) -> String {
    let short: String = head.chars().take(SHORT_COMMIT).collect();
    match branch {
        Some(branch) => format!("{branch}@{short}"),
        None => short,
    }
}

/// A URL do remote sem o que não muda o repositório: o esquema, o usuário, a porta, o `.git` e
/// a barra do fim, com o host em minúsculas. `git@host:org/repo.git`, `ssh://git@host/org/repo`
/// e `https://host/org/repo` ficam todas `host/org/repo`.
fn normalized_url(url: &str) -> String {
    let url = url.trim();
    let (rest, scheme) = match url.split_once("://") {
        Some((_, rest)) => (rest, true),
        None => (url, false),
    };
    let (authority, path) = if scheme {
        rest.split_once('/').unwrap_or((rest, ""))
    } else if let Some((host, path)) = rest.split_once(':').filter(|(host, _)| !host.contains('/'))
    {
        // A forma do scp, `usuario@host:caminho`.
        (host, path)
    } else {
        // Um caminho local fica como está.
        return trimmed(rest).to_owned();
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = if scheme {
        host.split(':').next().unwrap_or(host)
    } else {
        host
    };
    format!(
        "{}/{}",
        host.to_ascii_lowercase(),
        trimmed(path.trim_start_matches('/'))
    )
}

fn trimmed(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.strip_suffix(".git").unwrap_or(path)
}
