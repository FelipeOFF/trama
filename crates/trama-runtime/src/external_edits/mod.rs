//! As edições externas (#128, K20 a K25, K38 e ADR 0007): o agente fica sabendo do que mudou nos
//! arquivos sem ter sido ele, por outra thread do Trama, por um comando no terminal, inclusive os
//! que ele mesmo rodou, ou pela pessoa no editor.
//!
//! - **A base.** Cada thread guarda no banco, por arquivo de cada pasta que ela varre (a raiz do
//!   checkout ou cada membro do workspace virtual), o hash e, nos arquivos que ela leu ou gravou
//!   pelas tools, o conteúdo visto. A base avança quando a tool lê ou grava, e depois de cada
//!   varredura; ela fica no banco e sobrevive ao restart e à compactação.
//! - **A varredura.** No começo de cada rodada do turno de provider, e na abertura do turno ACP,
//!   cada pasta é varrida contra a base. Só os arquivos que a thread viu ganham diff; os outros
//!   vão pelo nome, como os gerados e os que passam dos limites. O rename é o arquivo que some e
//!   outro com o mesmo hash que aparece. O HEAD do git que se moveu vai de onde para onde, com as
//!   contagens do que o git mudou no lugar dos caminhos.
//! - **O bloco.** Um `<external-edits>` por pasta, numa mensagem no fim do contexto, só quando
//!   algo mudou, e nada é reenviado depois de uma compactação. Uma mudança gravada pela tool de
//!   outra thread diz qual thread.
//! - **O turno ACP.** O bloco vai no texto da abertura. O que mudou durante o turno conta como do
//!   agente e entra na base sem aviso, menos o que outra thread do Trama gravou.

mod block;
mod git;
mod scan;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use trama_core::{ContentBlock, Role, ThreadId, Turn};
use trama_db::{BaseChange, BaseFile, BaseWrite, EditWriter, ThreadScope};
use trama_tools::Seen;

use crate::bridge::Bridge;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::{RuntimeError, Settings, SettingsError};

use block::{Edited, HeadMoved, Report};
use scan::{Found, Scanned};

/// Liga o bloco.
pub const ENABLED_SETTING: &str = "external_edits.enabled";
/// Acima de quantas linhas mudadas um arquivo vai só pelo nome.
pub const MAX_FILE_DIFF_LINES_SETTING: &str = "external_edits.max_file_diff_lines";
/// Acima de quantos bytes de diff um arquivo vai só pelo nome.
pub const MAX_FILE_DIFF_BYTES_SETTING: &str = "external_edits.max_file_diff_bytes";
/// O teto do bloco de uma pasta.
pub const MAX_BLOCK_BYTES_SETTING: &str = "external_edits.max_block_bytes";
/// Os globs dos arquivos gerados, que vão só pelo nome.
pub const GENERATED_SETTING: &str = "external_edits.generated";

/// O maior conteúdo visto que a base guarda para o diff: 1 MiB, o limite de texto da árvore.
const CONTENT_LIMIT: usize = 1024 * 1024;

/// A frase que abre a mensagem dos blocos.
const LEAD: &str = "Files in the checkout changed since you last saw them, outside your own edit \
                    tools. Read a file again before editing it.";

/// O que as settings `external_edits.*` decidem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalEditsSettings {
    pub enabled: bool,
    pub max_file_diff_lines: usize,
    pub max_file_diff_bytes: usize,
    pub max_block_bytes: usize,
    pub generated: Vec<String>,
}

impl Default for ExternalEditsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_file_diff_lines: 1_000,
            max_file_diff_bytes: 65_536,
            max_block_bytes: 32_768,
            generated: [
                "*.lock",
                "package-lock.json",
                "npm-shrinkwrap.json",
                "pnpm-lock.yaml",
                "go.sum",
            ]
            .map(str::to_owned)
            .to_vec(),
        }
    }
}

impl ExternalEditsSettings {
    /// As settings das edições externas; um valor do tipo errado é recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let defaults = Self::default();
        Ok(Self {
            enabled: settings.get(ENABLED_SETTING)?.unwrap_or(defaults.enabled),
            max_file_diff_lines: settings
                .get(MAX_FILE_DIFF_LINES_SETTING)?
                .unwrap_or(defaults.max_file_diff_lines),
            max_file_diff_bytes: settings
                .get(MAX_FILE_DIFF_BYTES_SETTING)?
                .unwrap_or(defaults.max_file_diff_bytes),
            max_block_bytes: settings
                .get(MAX_BLOCK_BYTES_SETTING)?
                .unwrap_or(defaults.max_block_bytes),
            generated: settings
                .get(GENERATED_SETTING)?
                .unwrap_or(defaults.generated),
        })
    }
}

/// Uma pasta que a thread varre: a raiz do checkout ou um membro do workspace virtual.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Folder {
    /// A pasta real.
    root: PathBuf,
    /// O apelido do membro, que abre os caminhos que as tools aceitam.
    alias: Option<String>,
}

impl Folder {
    /// O caminho como as tools o aceitam.
    fn shown(&self, path: &str) -> String {
        match &self.alias {
            Some(alias) => format!("{alias}/{path}"),
            None => path.to_owned(),
        }
    }
}

/// As pastas da thread e o registro do que as tools dela veem.
#[derive(Debug)]
pub struct ExternalEdits {
    db: Bridge,
    thread: ThreadId,
    folders: Vec<Folder>,
    /// Se as edições externas valem na rodada: desligadas, as tools não gravam a base.
    enabled: AtomicBool,
}

impl ExternalEdits {
    /// As pastas do escopo da thread: os membros do workspace virtual, ou a raiz.
    pub fn new(db: Bridge, thread: ThreadId, scope: &ThreadScope) -> Self {
        let folders = if scope.members.is_empty() {
            vec![Folder {
                root: real(&scope.root),
                alias: None,
            }]
        } else {
            scope
                .members
                .iter()
                .map(|member| Folder {
                    root: real(&member.root),
                    alias: Some(member.alias.clone()),
                })
                .collect()
        };
        Self {
            db,
            thread,
            folders,
            enabled: AtomicBool::new(true),
        }
    }

    /// Grava na base o que as tools da thread leram e gravaram. Uma falha fica no log: a chamada
    /// já aconteceu, e a varredura seguinte acerta a base.
    pub async fn record(&self, seen: Vec<Seen>) {
        if seen.is_empty() || !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        for folder in &self.folders {
            let mut files = Vec::new();
            let mut removed = Vec::new();
            for seen in &seen {
                let Some(path) = scan::relative(&folder.root, &seen.path) else {
                    continue;
                };
                match &seen.content {
                    Some(content) => files.push(BaseWrite {
                        path,
                        hash: scan::hash(content),
                        size: content.len() as u64,
                        mtime: None,
                        seen: true,
                        content: (content.len() <= CONTENT_LIMIT).then(|| content.clone()),
                        written: seen.written,
                    }),
                    None => removed.push(path),
                }
            }
            if files.is_empty() && removed.is_empty() {
                continue;
            }
            let (thread, root) = (self.thread, folder.root.clone());
            let recorded = self
                .db
                .run(move |db| db.record_seen_files(thread, &root, &files, &removed))
                .await;
            if let Err(error) = recorded {
                tracing::warn!(%error, "external edits base not recorded");
            }
        }
    }
}

/// O caminho real da pasta, como o das tools; o dado, quando ela não existe.
fn real(root: &Path) -> PathBuf {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

/// No começo de cada rodada do turno de provider: varre as pastas da thread e, quando algo mudou
/// por fora, acrescenta o bloco ao fim do contexto.
pub async fn round(
    context: &TurnContext,
    settings: &ExternalEditsSettings,
) -> Result<(), RuntimeError> {
    let Some(text) = report(&context.inner, &context.external_edits, settings).await? else {
        return Ok(());
    };
    append(&context.inner, &context.turn, text).await
}

/// Na abertura do turno ACP: o bloco que vai no texto do prompt, gravado também no turno, quando
/// algo mudou por fora.
pub async fn acp_opened(inner: &Inner, turn: &Turn) -> Result<Option<String>, RuntimeError> {
    let Some((edits, settings)) = for_acp(inner, turn.thread_id).await? else {
        return Ok(None);
    };
    let Some(text) = report(inner, &edits, &settings).await? else {
        return Ok(None);
    };
    append(inner, turn, text.clone()).await?;
    Ok(Some(text))
}

/// No fim do turno ACP: o que mudou durante o turno é do agente e entra na base sem aviso, menos
/// o que a tool de outra thread do Trama gravou, que fica para o bloco seguinte. Uma falha fica no
/// log: o turno já fechou, e a abertura seguinte acerta a base.
pub async fn acp_closed(inner: &Inner, turn: &Turn) {
    if let Err(error) = absorb(inner, turn).await {
        tracing::warn!(%error, "external edits of the ACP turn not absorbed");
    }
}

/// Grava na base o que mudou durante o turno ACP.
async fn absorb(inner: &Inner, turn: &Turn) -> Result<(), RuntimeError> {
    let Some((edits, _)) = for_acp(inner, turn.thread_id).await? else {
        return Ok(());
    };
    for folder in &edits.folders {
        let Some((_, scanned)) = scanned(&edits, folder).await? else {
            continue;
        };
        let mut change = BaseChange {
            head: scanned.head.clone(),
            files: scanned.settled.clone(),
            removed: scanned
                .deleted
                .iter()
                .map(|(path, _)| path.clone())
                .collect(),
        };
        let others = writers(&edits, folder, &scanned).await?;
        let new = scanned
            .edited
            .iter()
            .map(|(path, _, found)| (path, found))
            .chain(scanned.created.iter().map(|(path, found)| (path, found)));
        for (path, found) in new {
            if !others.contains_key(path) {
                change.files.push(found.write(path, true, true));
            }
        }
        save(&edits, folder, change).await?;
    }
    Ok(())
}

/// As pastas e as settings de uma thread ACP; `None` com as edições externas desligadas, depois
/// de apagar a base.
async fn for_acp(
    inner: &Inner,
    thread: ThreadId,
) -> Result<Option<(ExternalEdits, ExternalEditsSettings)>, RuntimeError> {
    let (scope, workspace) = inner
        .db
        .run(move |db| {
            let workspace = db.thread(thread)?.workspace_id;
            Ok((db.thread_scope(thread)?, db.workspace_root(workspace)?))
        })
        .await?;
    let settings = ExternalEditsSettings::read(&inner.live_settings(workspace.as_deref())?)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "external edits settings rejected; using the defaults");
            ExternalEditsSettings::default()
        });
    let edits = ExternalEdits::new(inner.db.clone(), thread, &scope);
    if !settings.enabled {
        edits
            .db
            .run(move |db| db.clear_external_edit_base(thread))
            .await?;
        return Ok(None);
    }
    Ok(Some((edits, settings)))
}

/// Acrescenta a mensagem dos blocos ao fim do turno.
async fn append(inner: &Inner, turn: &Turn, text: String) -> Result<(), RuntimeError> {
    let (thread, id) = (turn.thread_id, turn.id);
    let content = vec![ContentBlock::Text { text }];
    inner
        .db
        .write(thread, move |db, version| {
            db.append_message(id, Role::User, content.clone(), version)
        })
        .await?;
    Ok(())
}

/// Varre as pastas, grava a base nova e devolve a mensagem dos blocos, quando algo mudou. Com as
/// edições externas desligadas, apaga a base, para a volta delas recomeçar sem aviso.
async fn report(
    inner: &Inner,
    edits: &ExternalEdits,
    settings: &ExternalEditsSettings,
) -> Result<Option<String>, RuntimeError> {
    edits.enabled.store(settings.enabled, Ordering::Relaxed);
    let thread = edits.thread;
    if !settings.enabled {
        edits
            .db
            .run(move |db| db.clear_external_edit_base(thread))
            .await?;
        return Ok(None);
    }
    let mut blocks = Vec::new();
    for folder in &edits.folders {
        if let Some(block) = folder_report(edits, folder, settings).await? {
            blocks.push(block);
        }
    }
    if blocks.is_empty() {
        return Ok(None);
    }
    let text = format!("{LEAD}\n\n{}", blocks.join("\n"));
    Ok(Some(inner.secrets.redactions().text(&text).into_owned()))
}

/// A varredura da pasta contra a base. Sem base, a varredura vira a base, sem aviso, e nada
/// volta.
async fn scanned(
    edits: &ExternalEdits,
    folder: &Folder,
) -> Result<Option<(trama_db::ExternalEditBase, Scanned)>, RuntimeError> {
    let (thread, root) = (edits.thread, folder.root.clone());
    let base = edits
        .db
        .run(move |db| db.external_edit_base(thread, &root))
        .await?;
    let root = folder.root.clone();
    let looked = base.clone();
    let scanned = tokio::task::spawn_blocking(move || scan::scan(&root, looked.as_ref()))
        .await
        .map_err(|_| RuntimeError::Stopped)?;
    let Some(base) = base else {
        let files = scanned
            .created
            .iter()
            .map(|(path, found)| found.write(path, false, false))
            .collect();
        let change = BaseChange {
            head: scanned.head,
            files,
            removed: Vec::new(),
        };
        save(edits, folder, change).await?;
        return Ok(None);
    };
    Ok(Some((base, scanned)))
}

async fn save(
    edits: &ExternalEdits,
    folder: &Folder,
    change: BaseChange,
) -> Result<(), RuntimeError> {
    let (thread, root) = (edits.thread, folder.root.clone());
    edits
        .db
        .run(move |db| db.save_external_edit_base(thread, &root, &change))
        .await
}

/// O bloco da pasta, quando algo mudou desde a base, com a base avançada até agora.
async fn folder_report(
    edits: &ExternalEdits,
    folder: &Folder,
    settings: &ExternalEditsSettings,
) -> Result<Option<String>, RuntimeError> {
    let Some((base, mut scanned)) = scanned(edits, folder).await? else {
        return Ok(None);
    };
    let moved = base.head.is_some() && scanned.head.is_some() && base.head != scanned.head;
    if !scanned.changed() && !moved {
        if !scanned.settled.is_empty() {
            let change = BaseChange {
                head: scanned.head.clone(),
                files: std::mem::take(&mut scanned.settled),
                removed: Vec::new(),
            };
            save(edits, folder, change).await?;
        }
        return Ok(None);
    }
    let by_git = if moved {
        let (from, to) = (base.head.clone(), scanned.head.clone());
        let root = folder.root.clone();
        let paths = tokio::task::spawn_blocking(move || {
            let (from, to) = (from?.commit?, to?.commit?);
            git::changed_paths(&root, &from, &to)
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?;
        paths.map_or(ByGit::Everything, ByGit::Paths)
    } else {
        ByGit::Nothing
    };
    let authors = writers(edits, folder, &scanned).await?;
    let olds = old_contents(edits, &scanned).await?;
    let (report, change) = assemble(folder, base, scanned, &authors, &olds, by_git, settings);
    save(edits, folder, change).await?;
    Ok((!report.is_empty()).then(|| block::render(&report, settings.max_block_bytes)))
}

/// A thread do Trama cuja tool gravou o conteúdo novo de cada arquivo novo ou mudado, como o
/// modelo a vê: o título ou o começo do id.
async fn writers(
    edits: &ExternalEdits,
    folder: &Folder,
    scanned: &Scanned,
) -> Result<std::collections::HashMap<String, String>, RuntimeError> {
    let wanted: Vec<(String, String)> = scanned
        .edited
        .iter()
        .map(|(path, _, found)| (path.clone(), found.hash.clone()))
        .chain(
            scanned
                .created
                .iter()
                .map(|(path, found)| (path.clone(), found.hash.clone())),
        )
        .collect();
    if wanted.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let (thread, root) = (edits.thread, folder.root.clone());
    edits
        .db
        .run(move |db| {
            let mut found = std::collections::HashMap::new();
            for (path, hash) in &wanted {
                let file = root.join(path);
                let writer = db
                    .external_edit_writers(thread, hash)?
                    .into_iter()
                    .find(|writer| writer.path == file);
                if let Some(writer) = writer {
                    found.insert(path.clone(), named(&writer));
                }
            }
            Ok(found)
        })
        .await
}

/// O título da thread, ou os 8 primeiros caracteres do id quando ela não tem título.
fn named(writer: &EditWriter) -> String {
    writer.title.clone().unwrap_or_else(|| {
        let id = writer.thread.to_string();
        id.get(..8).unwrap_or(&id).to_owned()
    })
}

/// O conteúdo que a base guardou de cada arquivo visto que mudou, pelo caminho.
async fn old_contents(
    edits: &ExternalEdits,
    scanned: &Scanned,
) -> Result<std::collections::HashMap<String, Vec<u8>>, RuntimeError> {
    let wanted: Vec<(String, String)> = scanned
        .edited
        .iter()
        .filter(|(_, old, found)| old.seen && old.stored && found.content.is_some())
        .map(|(path, old, _)| (path.clone(), old.hash.clone()))
        .collect();
    if wanted.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    edits
        .db
        .run(move |db| {
            let mut found = std::collections::HashMap::new();
            for (path, hash) in &wanted {
                if let Some(content) = db.external_edit_content(hash)? {
                    found.insert(path.clone(), content);
                }
            }
            Ok(found)
        })
        .await
}

/// O que a operação do git mudou, quando o HEAD se moveu.
enum ByGit {
    /// O HEAD não se moveu.
    Nothing,
    /// O git não comparou os dois commits: toda mudança conta como dele.
    Everything,
    /// Os caminhos que o git mudou entre os dois commits.
    Paths(HashSet<String>),
}

/// O relatório da pasta e a base nova: os renames pelo hash, as contagens do git quando o HEAD
/// se moveu e o diff dos arquivos vistos que cabem nos limites.
fn assemble(
    folder: &Folder,
    base: trama_db::ExternalEditBase,
    scanned: Scanned,
    authors: &std::collections::HashMap<String, String>,
    olds: &std::collections::HashMap<String, Vec<u8>>,
    by_git: ByGit,
    settings: &ExternalEditsSettings,
) -> (Report, BaseChange) {
    let Scanned {
        head,
        edited,
        mut created,
        deleted,
        settled,
    } = scanned;
    let mut change = BaseChange {
        head: head.clone(),
        files: settled,
        removed: Vec::new(),
    };
    let mut report = Report {
        member: folder.alias.clone(),
        ..Report::default()
    };
    // Pelo git: um caminho que a operação do git mudou entra só nas contagens.
    let from_git = |path: &str| match &by_git {
        ByGit::Nothing => false,
        ByGit::Everything => true,
        ByGit::Paths(paths) => paths.contains(path),
    };
    let mut counts = HeadMoved::default();
    for (path, old, found) in edited {
        change.files.push(found.write(&path, old.seen, false));
        if from_git(&path) {
            counts.edited += 1;
            continue;
        }
        report.edited.push(edited_entry(
            folder, &path, &old, &found, authors, olds, settings,
        ));
    }
    for (path, old) in deleted {
        change.removed.push(path.clone());
        let renamed = created.iter().position(|(_, found)| found.hash == old.hash);
        if let Some(index) = renamed {
            let (to, found) = created.remove(index);
            change.files.push(found.write(&to, old.seen, false));
            if from_git(&path) || from_git(&to) {
                counts.renamed += 1;
            } else {
                report
                    .renamed
                    .push((folder.shown(&path), folder.shown(&to)));
            }
        } else if from_git(&path) {
            counts.deleted += 1;
        } else {
            report.deleted.push(folder.shown(&path));
        }
    }
    for (path, found) in created {
        change.files.push(found.write(&path, false, false));
        if from_git(&path) {
            counts.created += 1;
        } else {
            report
                .created
                .push((folder.shown(&path), authors.get(&path).cloned()));
        }
    }
    if !matches!(by_git, ByGit::Nothing) {
        report.head = Some(HeadMoved {
            from: base.head.unwrap_or_default(),
            to: head.unwrap_or_default(),
            ..counts
        });
    }
    (report, change)
}

/// O arquivo mudado no bloco: com o diff quando a thread o viu, ele não é gerado e o diff cabe
/// nos limites; senão, só pelo nome.
fn edited_entry(
    folder: &Folder,
    path: &str,
    old: &BaseFile,
    found: &Found,
    authors: &std::collections::HashMap<String, String>,
    olds: &std::collections::HashMap<String, Vec<u8>>,
    settings: &ExternalEditsSettings,
) -> Edited {
    let compared = old
        .seen
        .then(|| olds.get(path).zip(found.content.as_ref()))
        .flatten()
        .and_then(|(old, new)| block::diff(old, new));
    let fits = |diff: &block::Diff| {
        !block::generated(path, &settings.generated)
            && diff.lines <= settings.max_file_diff_lines
            && diff.text.len() <= settings.max_file_diff_bytes
    };
    Edited {
        path: folder.shown(path),
        by: authors.get(path).cloned(),
        hunks: compared.as_ref().map(|diff| diff.hunks),
        diff: compared.filter(fits).map(|diff| diff.text),
    }
}

/// As pastas que a thread varre, como o turno de provider as guarda.
pub fn for_turn(inner: &Inner, thread: ThreadId, scope: &ThreadScope) -> Arc<ExternalEdits> {
    Arc::new(ExternalEdits::new(inner.db.clone(), thread, scope))
}
