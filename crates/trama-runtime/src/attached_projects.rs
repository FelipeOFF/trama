//! The projects attached to a thread (#150, L31): "Add Project to Thread" (⌘⇧A) adds a workspace
//! or a checkout to the thread, under an alias. The tools reach an attachment by its alias, as a
//! member of a virtual workspace, and the `<checkout-path>` notice at the end of the context lists
//! the attachments when they change (ADR 0007). The thread's own checkout stays the primary one,
//! where the terminal and the external agent start. Every change reaches every reader of the
//! instance as [`InstanceEvent::AttachmentsChanged`].

use std::path::{Path, PathBuf};

use trama_core::ThreadId;
use trama_db::Member;

use crate::instance_events::InstanceEvent;
use crate::{Runtime, RuntimeError};

/// A project the picker of "Add Project to Thread" offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachableProject {
    /// The project's name, as the sidebar shows it.
    pub name: String,
    /// The folder that attaching it adds to the thread.
    pub root: PathBuf,
}

/// The alias an attachment gets when none is asked for and its folder's name is not one.
const FALLBACK_ALIAS: &str = "project";

impl Runtime {
    /// Attaches the folder to the thread under the alias, or under its folder's name, made unique
    /// among the thread's projects, when none is asked for. The folder is opened as a workspace
    /// first, as "Add Project" does, so a folder the instance does not know yet joins it. Returns
    /// the thread's attachments.
    ///
    /// An alias that is not a plain folder name, or that the thread already uses, is refused with
    /// [`trama_db::DbError::AttachmentAlias`]; the thread's own checkout, a member of its virtual
    /// workspace or a project already attached, with [`trama_db::DbError::AlreadyAttached`].
    pub async fn attach_project(
        &self,
        thread: ThreadId,
        dir: &Path,
        alias: Option<&str>,
    ) -> Result<Vec<Member>, RuntimeError> {
        self.inner.db.run(move |db| db.thread(thread)).await?;
        let opened = self.open_workspace(dir).await?;
        let checkout = opened.opened.checkout.id;
        let asked = alias.map(str::to_owned);
        let named = folder_alias(&opened.opened.checkout.root);
        let attached = self
            .inner
            .db
            .run(move |db| {
                let alias = match asked {
                    Some(alias) => alias,
                    None => free_alias(&named, &taken(db, thread)?),
                };
                db.attach_to_thread(thread, &alias, checkout)
            })
            .await?;
        self.inner
            .events
            .send(InstanceEvent::AttachmentsChanged { thread });
        Ok(attached)
    }

    /// Takes the project with the alias out of the thread ("Removes a project folder from the
    /// current thread."); `false` when the thread had none under it.
    pub async fn detach_project(
        &self,
        thread: ThreadId,
        alias: &str,
    ) -> Result<bool, RuntimeError> {
        let alias = alias.to_owned();
        let removed = self
            .inner
            .db
            .run(move |db| db.detach_from_thread(thread, &alias))
            .await?;
        if removed {
            self.inner
                .events
                .send(InstanceEvent::AttachmentsChanged { thread });
        }
        Ok(removed)
    }

    /// The projects the picker of "Add Project to Thread" offers: each project of the instance
    /// with its root, the most recently opened first, but the thread's own and the ones already
    /// attached.
    pub async fn attachable_projects(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<AttachableProject>, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let own = db.thread(thread)?.workspace_id;
                let attached: Vec<PathBuf> = db
                    .thread_attachments(thread)?
                    .into_iter()
                    .map(|member| member.root)
                    .collect();
                let workspaces: Vec<_> = db
                    .list_workspaces()?
                    .into_iter()
                    .filter(|workspace| workspace.id != own)
                    .collect();
                let ids: Vec<_> = workspaces.iter().map(|workspace| workspace.id).collect();
                let roots = db.workspace_roots(&ids)?;
                Ok(workspaces
                    .into_iter()
                    .filter_map(|workspace| {
                        let root = roots.get(&workspace.id).cloned().flatten()?;
                        (!attached.contains(&root)).then_some(AttachableProject {
                            name: workspace.name,
                            root,
                        })
                    })
                    .collect())
            })
            .await
    }

    /// The projects attached to the thread, by when they were added.
    pub async fn thread_attachments(&self, thread: ThreadId) -> Result<Vec<Member>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.thread_attachments(thread))
            .await
    }
}

/// The aliases the thread already uses: its attachments and the members of its virtual workspace.
fn taken(db: &trama_db::Db, thread: ThreadId) -> Result<Vec<String>, trama_db::DbError> {
    let scope = db.thread_scope(thread)?;
    Ok(scope
        .members
        .iter()
        .chain(&scope.attachments)
        .map(|member| member.alias.clone())
        .collect())
}

/// The folder's name as an alias: each character an alias can't hold becomes `-`.
fn folder_alias(root: &Path) -> String {
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let alias: String = name
        .trim_start_matches('.')
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    if trama_db::alias_refusal(&alias).is_some() {
        FALLBACK_ALIAS.to_owned()
    } else {
        alias
    }
}

/// The alias, or the first of `alias-2`, `alias-3`… that the thread does not use.
fn free_alias(alias: &str, taken: &[String]) -> String {
    if !taken.iter().any(|used| used == alias) {
        return alias.to_owned();
    }
    // One more than the aliases taken always finds a free one.
    (2..=taken.len() + 2)
        .map(|n| format!("{alias}-{n}"))
        .find(|candidate| !taken.iter().any(|used| used == candidate))
        .unwrap_or_else(|| alias.to_owned())
}
