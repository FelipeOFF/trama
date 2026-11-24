//! O workspace virtual (#131, K31 e K32): a criação pela lista de membros e a leitura da setting
//! `workspace.members` do arquivo da pasta gerenciada a cada abertura.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;
use trama_core::{Checkout, ThreadId, WorkspaceId, WorkspaceKind};
use trama_db::{DbError, Member, MemberWarning, Opened, ThreadScope};

use crate::runtime::{Inner, WORKSPACE_DIR};
use crate::settings::{self, Scope as SettingsScope};
use crate::{Runtime, RuntimeError};

/// A setting com a lista de membros.
pub const MEMBERS_SETTING: &str = "workspace.members";

/// O workspace virtual criado.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VirtualWorkspace {
    /// O workspace, aberto no checkout da raiz gerenciada.
    pub opened: Opened,
    /// O arquivo de settings da pasta gerenciada, com a lista de membros.
    pub settings: PathBuf,
    /// O que a pessoa precisa saber dos membros.
    pub warnings: Vec<MemberWarning>,
}

impl Runtime {
    /// Cria um workspace virtual com o nome e os membros dados (K32): a pasta gerenciada em
    /// `workspaces/<id>` no diretório da instância, com os membros na setting
    /// `workspace.members` do arquivo de settings dela, e os membros registrados.
    pub async fn create_virtual_workspace(
        &self,
        name: &str,
        members: &[(String, PathBuf)],
    ) -> Result<VirtualWorkspace, RuntimeError> {
        let name = name.to_owned();
        let managed = self.inner.instance.workspaces();
        let opened = self
            .inner
            .db
            .run(move |db| db.create_virtual_workspace(&name, &managed))
            .await?;
        let settings = settings_file(&opened.checkout.root);
        let listed: BTreeMap<&str, String> = members
            .iter()
            .map(|(alias, path)| (alias.as_str(), path.display().to_string()))
            .collect();
        let content = json!({ "workspace": { "members": listed } });
        let written = serde_json::to_vec_pretty(&content)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                std::fs::create_dir_all(settings.parent().unwrap_or(&settings))?;
                std::fs::write(&settings, bytes)
            });
        written.map_err(|source| RuntimeError::WorkspaceSettings {
            path: settings.clone(),
            source,
        })?;
        let warnings = sync(&self.inner, opened.workspace.id, &opened.checkout.root).await?;
        let workspace = opened.workspace.id;
        let checkout = opened.checkout.id;
        let opened = self
            .inner
            .db
            .run(move |db| {
                Ok(Opened {
                    workspace: db.workspace(workspace)?,
                    checkout: db.checkout(checkout)?,
                    repositories: db.repositories(workspace)?,
                    warnings: opened.warnings,
                })
            })
            .await?;
        Ok(VirtualWorkspace {
            opened,
            settings,
            warnings,
        })
    }
}

impl Runtime {
    /// Os membros do workspace, pelo apelido; nenhum num workspace que é um diretório.
    pub async fn members(&self, workspace: WorkspaceId) -> Result<Vec<Member>, RuntimeError> {
        self.inner.db.run(move |db| db.members(workspace)).await
    }

    /// O checkout da raiz do workspace virtual, quando o checkout aberto é um membro dele.
    pub async fn virtual_root(&self, opened: &Opened) -> Result<Option<Checkout>, RuntimeError> {
        let opened = opened.clone();
        self.inner
            .db
            .run(move |db| {
                virtual_root(db, &opened)?
                    .map(|root| db.checkout(root))
                    .transpose()
            })
            .await
    }
}

/// O escopo da thread, do banco, com os membros da raiz de um workspace virtual registrados para
/// as leituras dos arquivos do Claude Code e do índice de arquivos deste processo: a lista chega
/// pelo runtime, nunca por um arquivo da pasta.
pub fn thread_scope(db: &trama_db::Db, thread: ThreadId) -> Result<ThreadScope, DbError> {
    let scope = db.thread_scope(thread)?;
    if !scope.members.is_empty() {
        let members = scope
            .members
            .iter()
            .map(|member| (member.alias.clone(), member.root.clone()))
            .collect();
        trama_extensions::claude_code::register_members(&scope.root, members);
    }
    Ok(scope)
}

/// O arquivo de settings da raiz.
fn settings_file(root: &Path) -> PathBuf {
    root.join(WORKSPACE_DIR).join(settings::FILE_NAME)
}

/// Grava os membros do workspace virtual como a setting `workspace.members` do arquivo da pasta
/// gerenciada diz agora; num workspace que é um diretório, não faz nada.
pub async fn sync(
    inner: &Inner,
    workspace: WorkspaceId,
    root: &Path,
) -> Result<Vec<MemberWarning>, RuntimeError> {
    let members = members(inner, root)?;
    let (warnings, listed) = inner
        .db
        .run(move |db| match db.set_members(workspace, &members) {
            Ok(warnings) => Ok((warnings, Some(db.members(workspace)?))),
            // Num workspace que é um diretório, não há membros a gravar.
            Err(DbError::NotVirtual { .. }) => Ok((Vec::new(), None)),
            Err(error) => Err(error),
        })
        .await?;
    if let Some(listed) = listed {
        link(root, &listed);
        let accepted: Vec<(String, PathBuf)> = listed
            .iter()
            .map(|member| (member.alias.clone(), member.root.clone()))
            .collect();
        trama_extensions::claude_code::register_members(root, accepted);
    }
    Ok(warnings)
}

/// Deixa na pasta gerenciada um link por membro, com o apelido, para o `cd <apelido>` do
/// terminal chegar a ele pelo `CDPATH`, e tira os links de quem saiu. Um link que não pôde ser
/// gravado só deixa o `cd` sem atalho.
fn link(root: &Path, members: &[Member]) {
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let current = std::fs::read_link(&path).ok();
            let wanted = members
                .iter()
                .find(|member| entry.file_name() == member.alias.as_str())
                .map(|member| &member.root);
            if current.is_some() && current.as_ref() != wanted {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    for member in members {
        let path = root.join(&member.alias);
        if std::fs::read_link(&path).ok().as_ref() != Some(&member.root) {
            let _ = std::os::unix::fs::symlink(&member.root, &path);
        }
    }
}

/// Os membros que o arquivo de settings da raiz lista, com o `~/` trocado pela pasta home.
fn members(inner: &Inner, root: &Path) -> Result<Vec<(String, PathBuf)>, RuntimeError> {
    let settings = inner.settings(Some(root))?;
    let mut listed = Vec::new();
    for (scope, _, value) in settings.each_file(MEMBERS_SETTING) {
        if scope != SettingsScope::Workspace {
            continue;
        }
        let Some(object) = value.as_object() else {
            continue;
        };
        for (alias, path) in object {
            let Some(path) = path.as_str() else {
                continue;
            };
            listed.push((alias.clone(), expand(path, inner.home.as_deref())));
        }
    }
    Ok(listed)
}

/// O caminho com o `~/` do começo trocado pela pasta home.
fn expand(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// O checkout da raiz do workspace virtual, quando o checkout aberto é um membro dele.
pub fn virtual_root(
    db: &trama_db::Db,
    opened: &Opened,
) -> Result<Option<trama_core::CheckoutId>, trama_db::DbError> {
    if opened.workspace.kind != WorkspaceKind::Virtual {
        return Ok(None);
    }
    let member = db
        .members(opened.workspace.id)?
        .into_iter()
        .any(|member| member.checkout == opened.checkout.id);
    if !member {
        return Ok(None);
    }
    let root = db.workspace_root(opened.workspace.id)?;
    Ok(db
        .checkouts(opened.workspace.id)?
        .into_iter()
        .find(|checkout| Some(&checkout.root) == root.as_ref())
        .map(|checkout| checkout.id))
}
