//! O checkout isolado por thread (#129, K09 a K19 e K38 do grill do M5b, ADR 0008).
//!
//! Uma thread isolada trabalha numa cópia própria do checkout de origem, e a pasta original só
//! muda quando a pessoa ou o agente mesclam:
//!
//! - **num repositório com git**, a cópia é um git worktree numa branch nova `trama/<título>`, no
//!   commit atual da origem ou na `git.starting_branch`, e o merge é um `git merge --no-ff`;
//! - **numa pasta sem git**, é uma linha do tempo do M2 montada numa pasta, e o merge é o
//!   `merge_timeline`, com a lista dos arquivos que os dois lados mexeram;
//! - **num workspace com repositórios internos**, a raiz vem pela linha do tempo e cada
//!   repositório ganha um worktree no mesmo caminho relativo;
//! - **num workspace virtual**, cada membro ganha a sua cópia, pelo apelido.
//!
//! A cópia nasce sem os arquivos ignorados, roda o prepare e o hook `WorktreeCreate`, e é
//! recolhida ao arquivar, ao apagar ou no `trama checkout prune`, com o `WorktreeRemove`.

mod block;
mod create;
mod git;
mod merge;
mod teardown;
pub mod tool;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use trama_core::ThreadId;
use trama_db::Isolation;

use crate::settings::Settings;
use crate::{Runtime, RuntimeError, SettingsError};

pub use block::{opened, round};
pub use merge::{GitMerge, MergeReport, PieceMerge, PieceOutcome};
pub use teardown::{Ahead, CheckoutListing, Left, PieceLeft, Pruned, Unmerged};

pub use create::create;
pub use teardown::sync_copies;

/// A setting do checkout das threads novas.
pub const NEW_THREAD_CHECKOUT_SETTING: &str = "workspace.new_thread_checkout";
/// A setting da pasta dos checkouts isolados.
pub const ISOLATED_CHECKOUT_DIR_SETTING: &str = "workspace.isolated_checkout_dir";
/// A setting dos dias sem turno de um checkout isolado fora de uso.
pub const ISOLATED_IDLE_DAYS_SETTING: &str = "workspace.isolated_idle_days";
/// A setting da branch de partida de cada repositório.
pub const STARTING_BRANCH_SETTING: &str = "git.starting_branch";
/// A setting do prazo do prepare de cada peça da cópia.
pub const PREPARE_TIMEOUT_SETTING: &str = "workspace.prepare_timeout_secs";
/// A setting das tools que rodam sem pedir confirmação.
pub const PERMISSIONS_ALLOW_SETTING: &str = "permissions.allow";
/// O mínimo de GiB livres, do monitor da máquina, abaixo do qual a thread fica em `local`.
const DISK_MIN_SETTING: &str = "machine.disk_min_free_gib";

/// Onde uma thread nova trabalha.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckoutMode {
    /// Direto na pasta do checkout.
    #[default]
    Local,
    /// Num checkout isolado, uma cópia só dela.
    Isolated,
}

/// Onde fica a cópia.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CheckoutDir {
    #[default]
    Instance,
    Beside,
}

/// As settings dos checkouts isolados.
#[derive(Debug, Clone)]
struct IsolationSettings {
    dir: CheckoutDir,
    idle_days: u64,
    starting: BTreeMap<String, String>,
    disk_min_gib: f64,
    /// Quanto o prepare de uma peça pode rodar antes de ser interrompido.
    prepare_timeout: std::time::Duration,
}

impl IsolationSettings {
    fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self {
            dir: settings
                .get(ISOLATED_CHECKOUT_DIR_SETTING)?
                .unwrap_or_default(),
            idle_days: settings.get(ISOLATED_IDLE_DAYS_SETTING)?.unwrap_or(14),
            starting: settings
                .get::<BTreeMap<String, Option<String>>>(STARTING_BRANCH_SETTING)?
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(repository, branch)| Some((repository, branch?)))
                .collect(),
            disk_min_gib: settings.get::<f64>(DISK_MIN_SETTING)?.unwrap_or(20.0),
            prepare_timeout: std::time::Duration::from_secs(
                settings.get(PREPARE_TIMEOUT_SETTING)?.unwrap_or(600),
            ),
        })
    }
}

/// As tools que as settings liberam de pedir confirmação.
pub fn allowed(settings: &Settings) -> Result<Vec<String>, SettingsError> {
    Ok(settings
        .get::<Vec<String>>(PERMISSIONS_ALLOW_SETTING)?
        .unwrap_or_default())
}

/// O resultado de isolar uma thread: a cópia, se ela nasceu, e o que a pessoa precisa saber.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Isolated {
    /// A cópia; `None` quando a thread ficou em `local`, com o motivo nos avisos.
    pub isolation: Option<Isolation>,
    /// Os avisos para a pessoa, em PT-BR.
    pub notices: Vec<String>,
}

/// Onde uma peça fica na cópia, pelo rótulo dela: a raiz, mostrada como `.`, o caminho de um
/// repositório interno ou o apelido de um membro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceLabel(String);

impl PieceLabel {
    /// O lugar da peça com o rótulo gravado, vazio na raiz.
    pub fn of(label: &str) -> Self {
        Self(label.to_owned())
    }

    /// O rótulo gravado, vazio na raiz.
    pub fn label(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PieceLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            f.write_str(".")
        } else {
            f.write_str(&self.0)
        }
    }
}

/// O nome curto da thread nas pastas e na branch: o título em minúsculas, com letras, dígitos e
/// `-`, ou `thread-` e o começo do id.
fn slug(thread: ThreadId, title: Option<&str>) -> String {
    let mut slug = String::new();
    for character in title
        .unwrap_or_default()
        .chars()
        .flat_map(char::to_lowercase)
    {
        let character = fold_accent(character);
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() {
        let id = thread.to_string();
        format!("thread-{}", &id[..8.min(id.len())])
    } else {
        slug
    }
}

/// A letra sem acento, nas letras do português.
const fn fold_accent(character: char) -> char {
    match character {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    }
}

/// A pasta mais próxima de `dir` que existe, onde o disco é medido.
fn existing_ancestor(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|ancestor| ancestor.is_dir())
        .map_or_else(|| dir.to_path_buf(), Path::to_path_buf)
}

impl Runtime {
    /// O checkout isolado da thread, vivo ou recolhido, se ela já teve um.
    pub async fn thread_isolation(
        &self,
        thread: ThreadId,
    ) -> Result<Option<Isolation>, RuntimeError> {
        self.inner.db.run(move |db| db.isolation(thread)).await
    }

    /// Isola uma thread que trabalha em `local` (K14): cria a cópia do checkout dela, e ela passa
    /// a trabalhar nela. Só vai de local para isolado; a volta é pelo merge e pelo recolhimento.
    /// Uma thread com turno aberto, ou já isolada, é recusada. Com pouco disco, ou quando a cópia
    /// não pôde nascer, a thread fica em `local`, e o motivo vem nos avisos.
    pub async fn isolate_thread(&self, thread: ThreadId) -> Result<Isolated, RuntimeError> {
        let (found, open, isolation) = self
            .inner
            .db
            .run(move |db| {
                Ok((
                    db.thread(thread)?,
                    db.open_turn(thread)?,
                    db.isolation(thread)?,
                ))
            })
            .await?;
        if open.is_some() {
            return Err(RuntimeError::IsolationRefused {
                thread,
                reason: "ela tem um turno aberto".to_owned(),
            });
        }
        if isolation.as_ref().is_some_and(Isolation::is_live) {
            return Err(RuntimeError::IsolationRefused {
                thread,
                reason: "ela já trabalha num checkout isolado".to_owned(),
            });
        }
        let (events, mut notices) = tokio::sync::mpsc::unbounded_channel();
        let isolation = create(
            &self.inner,
            thread,
            found.title.as_deref(),
            found.checkout_id,
            &events,
        )
        .await?;
        drop(events);
        let mut shown = Vec::new();
        while let Some(event) = notices.recv().await {
            if let crate::TurnEvent::IsolationNotice { notice } = event {
                shown.push(notice);
            } else if let crate::TurnEvent::Hook(notice) = event {
                shown.push(notice.text);
            }
        }
        Ok(Isolated {
            isolation,
            notices: shown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slug_keeps_letters_and_digits_of_the_title_without_accents() {
        let thread = ThreadId::new();
        assert_eq!(
            slug(thread, Some("Refatora o Parser 2!")),
            "refatora-o-parser-2"
        );
        assert_eq!(slug(thread, Some("Ação rápida")), "acao-rapida");
        assert_eq!(slug(thread, Some("éíóúñ ç")), "eioun-c");
        let long = "a".repeat(60);
        assert_eq!(slug(thread, Some(&long)).len(), 40);
    }

    #[test]
    fn without_a_title_the_slug_is_the_start_of_the_id() {
        let thread = ThreadId::new();
        let id = thread.to_string();
        assert_eq!(slug(thread, None), format!("thread-{}", &id[..8]));
        assert_eq!(slug(thread, Some(" !! ")), format!("thread-{}", &id[..8]));
    }
}
