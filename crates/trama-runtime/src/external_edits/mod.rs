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
//!   agente e entra na base sem aviso, menos o que outra thread do Trama gravou e o que a pessoa
//!   salvou no editor de arquivos durante o turno (L163).

mod block;
mod git;
mod scan;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use trama_core::{ThreadId, Turn, TurnId};
use trama_db::{
    BaseChange, BaseFile, BaseWrite, EditWriter, ExternalEditBase, SeenFiles, ThreadScope,
};
use trama_tools::Seen;

use crate::bridge::Bridge;
use crate::instance_events::InstanceEvents;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::{RuntimeError, Settings, SettingsError};

use block::{Edited, HeadMoved, Named, Report};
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

/// Uma pasta que a thread varre: a raiz do checkout, um repositório interno dela ou um membro do
/// workspace virtual.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Folder {
    /// A pasta real.
    root: PathBuf,
    /// Como o bloco a nomeia e o prefixo dos caminhos que as tools aceitam: o apelido do membro ou
    /// o caminho do repositório interno, relativo à raiz.
    named: Option<Named>,
    /// Os repositórios internos, pelo caminho relativo, que têm pasta própria e ficam fora desta.
    inner: Vec<String>,
}

impl Folder {
    /// O caminho como as tools o aceitam.
    fn shown(&self, path: &str) -> String {
        match &self.named {
            Some(named) => format!("{}/{path}", named.prefix()),
            None => path.to_owned(),
        }
    }
}

/// As pastas do escopo da thread: os membros do workspace virtual ou, fora dele, a raiz e cada
/// repositório interno dela, que tem o HEAD dele (K25).
fn folders(scope: &ThreadScope) -> Vec<Folder> {
    if let trama_core::Folders::Members(members) = scope.folders() {
        return members
            .iter()
            .map(|member| Folder {
                root: real(&member.root),
                named: Some(Named::Member(member.alias.clone())),
                inner: Vec::new(),
            })
            .collect();
    }
    let root = real(&scope.root);
    let inner: Vec<(String, PathBuf)> = scope
        .repositories
        .iter()
        .map(|listed| real(&listed.dir))
        .filter_map(|dir| Some((scan::relative(&root, &dir)?, dir)))
        .collect();
    let mut folders = vec![Folder {
        root,
        named: None,
        inner: inner.iter().map(|(relative, _)| relative.clone()).collect(),
    }];
    folders.extend(inner.into_iter().map(|(relative, dir)| Folder {
        root: dir,
        named: Some(Named::Repository(relative)),
        inner: Vec::new(),
    }));
    folders
}

/// As pastas da thread e o registro do que as tools dela veem.
#[derive(Debug)]
pub struct ExternalEdits {
    db: Bridge,
    thread: ThreadId,
    /// The turn whose tools write, for the line authorship (#209); none outside a provider turn.
    turn: Option<TurnId>,
    /// Where the line authorship tells who wrote.
    events: InstanceEvents,
    folders: Vec<Folder>,
    /// Se as edições externas valem na rodada: desligadas, as tools só marcam a autoria do que
    /// gravam, para as outras threads (K24).
    enabled: AtomicBool,
}

impl ExternalEdits {
    /// As pastas do escopo da thread.
    pub fn new(inner: &Inner, thread: ThreadId, turn: Option<TurnId>, scope: &ThreadScope) -> Self {
        Self {
            db: inner.db.clone(),
            thread,
            turn,
            events: inner.events.clone(),
            folders: folders(scope),
            enabled: AtomicBool::new(true),
        }
    }

    /// A pasta mais funda que contém o caminho: um repositório interno antes da raiz.
    fn folder_of(&self, path: &Path) -> Option<(&Folder, String)> {
        self.folders
            .iter()
            .filter_map(|folder| Some((folder, scan::relative(&folder.root, path)?)))
            .max_by_key(|(folder, _)| folder.root.components().count())
    }

    /// Records the file writes before the tool releases the checkout's edit reservation.
    pub fn record_line_writes(&self, seen: &[Seen]) {
        let writer = (self.thread, self.turn);
        crate::line_authors::record_tool_writes(&self.db, &self.events, writer, seen);
    }

    /// Grava na base o que as tools da thread leram e gravaram, numa transação só. Com as edições
    /// externas desligadas, só a autoria das gravações é marcada. Uma falha fica no log: a
    /// chamada já aconteceu, e a varredura seguinte acerta a base.
    pub async fn record(&self, seen: Vec<Seen>) {
        let enabled = self.enabled.load(Ordering::Relaxed);
        let mut folders: Vec<SeenFiles> = Vec::new();
        for seen in seen.iter().filter(|seen| enabled || seen.written) {
            let Some((folder, path)) = self.folder_of(&seen.path) else {
                continue;
            };
            let index = folders
                .iter()
                .position(|listed| listed.root == folder.root)
                .unwrap_or_else(|| {
                    folders.push(SeenFiles {
                        root: folder.root.clone(),
                        ..SeenFiles::default()
                    });
                    folders.len() - 1
                });
            let listed = &mut folders[index];
            match &seen.content {
                Some(content) => listed.files.push(BaseWrite {
                    path,
                    hash: scan::hash(content),
                    size: content.len() as u64,
                    mtime: None,
                    seen: true,
                    content: (content.len() <= CONTENT_LIMIT).then(|| content.clone()),
                    written: seen.written,
                }),
                None => listed.removed.push(path),
            }
        }
        if folders.is_empty() {
            return;
        }
        let thread = self.thread;
        let recorded = self
            .db
            .run(move |db| db.record_seen(thread, &folders))
            .await;
        if let Err(error) = recorded {
            tracing::warn!(%error, "external edits base not recorded");
        }
    }

    /// A base de cada pasta, numa leitura só, e a varredura de cada uma contra ela.
    async fn scan_all(&self) -> Result<Vec<(Option<ExternalEditBase>, Scanned)>, RuntimeError> {
        let thread = self.thread;
        let roots: Vec<PathBuf> = self
            .folders
            .iter()
            .map(|folder| folder.root.clone())
            .collect();
        let bases = self
            .db
            .run(move |db| db.external_edit_bases(thread, &roots))
            .await?;
        let folders = self.folders.clone();
        tokio::task::spawn_blocking(move || {
            folders
                .iter()
                .zip(bases)
                .map(|(folder, base)| {
                    let scanned = scan::scan(&folder.root, base.as_ref(), &folder.inner);
                    (base, scanned)
                })
                .collect()
        })
        .await
        .map_err(|_| RuntimeError::Stopped)
    }

    /// Grava as bases novas das pastas numa transação só.
    async fn save_all(&self, changes: Vec<(PathBuf, BaseChange)>) -> Result<(), RuntimeError> {
        if changes.is_empty() {
            return Ok(());
        }
        let thread = self.thread;
        self.db
            .run(move |db| db.save_external_edit_bases(thread, &changes))
            .await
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
    let scans = edits.scan_all().await?;
    let compared: Vec<(&Folder, &Scanned)> = edits
        .folders
        .iter()
        .zip(&scans)
        .filter(|(_, (base, _))| base.is_some())
        .map(|(folder, (_, scanned))| (folder, scanned))
        .collect();
    let others = authors(&edits, &compared).await?;
    let person = person_written(&edits, &compared, turn).await?;
    let mut changes = Vec::new();
    for (folder, (base, scanned)) in edits.folders.iter().zip(scans) {
        if base.is_none() {
            changes.push((folder.root.clone(), first_base(scanned)));
            continue;
        }
        let mut change = BaseChange {
            head: scanned.head.clone(),
            files: scanned.settled.clone(),
            removed: scanned
                .deleted
                .iter()
                .map(|(path, _)| path.clone())
                .collect(),
        };
        let new = scanned
            .edited
            .iter()
            .map(|(path, _, found)| (path, found))
            .chain(scanned.created.iter().map(|(path, found)| (path, found)));
        for (path, found) in new {
            let absolute = folder.root.join(path);
            if !others.contains_key(&absolute) && !person.contains(&absolute) {
                change.files.push(found.write(path, true, true));
            }
        }
        changes.push((folder.root.clone(), change));
    }
    edits.save_all(changes).await
}

/// The changed files, by absolute path, that the person saved from the file editor since the turn
/// started: they stay out of the base, for the next block, as the person's (L163).
async fn person_written(
    edits: &ExternalEdits,
    compared: &[(&Folder, &Scanned)],
    turn: &Turn,
) -> Result<HashSet<PathBuf>, RuntimeError> {
    let paths: Vec<PathBuf> = compared
        .iter()
        .flat_map(|(folder, scanned)| {
            scanned
                .edited
                .iter()
                .map(|(path, _, _)| path)
                .chain(scanned.created.iter().map(|(path, _)| path))
                .map(|path| folder.root.join(path))
        })
        .collect();
    if paths.is_empty() {
        return Ok(HashSet::new());
    }
    let since = turn.started_at;
    edits
        .db
        .run(move |db| db.person_wrote_since(&paths, since))
        .await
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
            Ok((
                crate::virtual_workspace::thread_scope(db, thread)?,
                db.workspace_root(workspace)?,
            ))
        })
        .await?;
    let settings = ExternalEditsSettings::read(&inner.live_settings(workspace.as_deref())?)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "external edits settings rejected; using the defaults");
            ExternalEditsSettings::default()
        });
    let edits = ExternalEdits::new(inner, thread, None, &scope);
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
    inner
        .db
        .write(thread, move |db, version| {
            crate::state_block::append_text(db, id, text.clone(), version)
        })
        .await?;
    Ok(())
}

/// A base de uma pasta que a thread ainda não varreu: a varredura inteira, sem aviso.
fn first_base(scanned: Scanned) -> BaseChange {
    BaseChange {
        files: scanned
            .created
            .iter()
            .map(|(path, found)| found.write(path, false, false))
            .collect(),
        head: scanned.head,
        removed: Vec::new(),
    }
}

/// Uma pasta com algo a avisar: a base, a varredura e se o HEAD se moveu.
struct Pending<'a> {
    folder: &'a Folder,
    base: ExternalEditBase,
    scanned: Scanned,
    moved: bool,
}

/// Varre as pastas, grava a base nova e devolve a mensagem dos blocos, quando algo mudou. Com as
/// edições externas desligadas, apaga a base, para a volta delas recomeçar sem aviso. A leitura
/// das bases, a autoria, os conteúdos vistos e a gravação vão ao banco uma vez cada.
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
    let (mut changes, pending) = classify(&edits.folders, edits.scan_all().await?);
    let compared: Vec<(&Folder, &Scanned)> = pending
        .iter()
        .map(|pending| (pending.folder, &pending.scanned))
        .collect();
    let authors = authors(edits, &compared).await?;
    let olds = old_contents(edits, &pending).await?;
    let mut blocks = Vec::new();
    for pending in pending {
        let folder = pending.folder;
        let by_git = by_git(folder, &pending, inner.home.as_deref()).await?;
        let (report, change) = assemble(pending, &authors, &olds, by_git, settings);
        changes.push((folder.root.clone(), change));
        if !report.is_empty() {
            blocks.push(block::render(&report, settings.max_block_bytes));
        }
    }
    edits.save_all(changes).await?;
    if blocks.is_empty() {
        return Ok(None);
    }
    let text = format!("{LEAD}\n\n{}", blocks.join("\n"));
    Ok(Some(inner.redactions().text(&text).into_owned()))
}

/// Separa as pastas varridas: a base nova das que não têm o que avisar, e as que têm.
fn classify(
    folders: &[Folder],
    scans: Vec<(Option<ExternalEditBase>, Scanned)>,
) -> (Vec<(PathBuf, BaseChange)>, Vec<Pending<'_>>) {
    let mut changes = Vec::new();
    let mut pending = Vec::new();
    for (folder, (base, mut scanned)) in folders.iter().zip(scans) {
        let Some(base) = base else {
            changes.push((folder.root.clone(), first_base(scanned)));
            continue;
        };
        let moved = base.head.is_some() && scanned.head.is_some() && base.head != scanned.head;
        if scanned.changed() || moved {
            pending.push(Pending {
                folder,
                base,
                scanned,
                moved,
            });
        } else if !scanned.settled.is_empty() {
            let change = BaseChange {
                head: scanned.head.clone(),
                files: std::mem::take(&mut scanned.settled),
                removed: Vec::new(),
            };
            changes.push((folder.root.clone(), change));
        }
    }
    (changes, pending)
}

/// O que a operação do git mudou na pasta, quando o HEAD dela se moveu.
async fn by_git(
    folder: &Folder,
    pending: &Pending<'_>,
    home: Option<&Path>,
) -> Result<ByGit, RuntimeError> {
    if !pending.moved {
        return Ok(ByGit::Nothing);
    }
    let (from, to) = (pending.base.head.clone(), pending.scanned.head.clone());
    let root = folder.root.clone();
    let env = crate::git::environment(home);
    let paths = tokio::task::spawn_blocking(move || {
        let (from, to) = (from?.commit?, to?.commit?);
        git::changed_paths(&env, &root, &from, &to)
    })
    .await
    .map_err(|_| RuntimeError::Stopped)?;
    Ok(paths.map_or(ByGit::Everything, ByGit::Paths))
}

/// A thread do Trama cuja tool gravou o conteúdo novo de cada arquivo novo ou mudado, pelo
/// caminho absoluto, como o modelo a vê: o título ou o começo do id. Uma leitura só.
async fn authors(
    edits: &ExternalEdits,
    compared: &[(&Folder, &Scanned)],
) -> Result<HashMap<PathBuf, String>, RuntimeError> {
    let wanted: Vec<(PathBuf, String)> = compared
        .iter()
        .flat_map(|(folder, scanned)| {
            scanned
                .edited
                .iter()
                .map(|(path, _, found)| (path, found))
                .chain(scanned.created.iter().map(|(path, found)| (path, found)))
                .map(|(path, found)| (folder.root.join(path), found.hash.clone()))
        })
        .collect();
    if wanted.is_empty() {
        return Ok(HashMap::new());
    }
    let thread = edits.thread;
    let found = edits
        .db
        .run(move |db| db.external_edit_authors(thread, &wanted))
        .await?;
    Ok(found
        .into_iter()
        .map(|(path, writer)| (path, named(&writer)))
        .collect())
}

/// O título da thread, ou o começo do id quando ela não tem título.
fn named(writer: &EditWriter) -> String {
    writer
        .title
        .clone()
        .unwrap_or_else(|| writer.thread.short())
}

/// O conteúdo que a base guardou de cada arquivo visto que mudou, pelo hash. Uma leitura só.
async fn old_contents(
    edits: &ExternalEdits,
    pending: &[Pending<'_>],
) -> Result<HashMap<String, Vec<u8>>, RuntimeError> {
    let wanted: Vec<String> = pending
        .iter()
        .flat_map(|pending| &pending.scanned.edited)
        .filter(|(_, old, found)| old.seen && old.stored && found.content.is_some())
        .map(|(_, old, _)| old.hash.clone())
        .collect();
    if wanted.is_empty() {
        return Ok(HashMap::new());
    }
    edits
        .db
        .run(move |db| db.external_edit_contents(&wanted))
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

/// O que o relatório de uma pasta consulta: a autoria pelo caminho absoluto e os conteúdos
/// vistos pelo hash.
struct Lookups<'a> {
    folder: &'a Folder,
    authors: &'a HashMap<PathBuf, String>,
    olds: &'a HashMap<String, Vec<u8>>,
}

impl Lookups<'_> {
    fn author(&self, path: &str) -> Option<String> {
        self.authors.get(&self.folder.root.join(path)).cloned()
    }
}

/// O relatório da pasta e a base nova: os renames pelo hash, as contagens do git quando o HEAD
/// se moveu e o diff dos arquivos vistos que cabem nos limites.
fn assemble(
    pending: Pending<'_>,
    authors: &HashMap<PathBuf, String>,
    olds: &HashMap<String, Vec<u8>>,
    by_git: ByGit,
    settings: &ExternalEditsSettings,
) -> (Report, BaseChange) {
    let Pending {
        folder,
        base,
        scanned,
        ..
    } = pending;
    let lookups = Lookups {
        folder,
        authors,
        olds,
    };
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
        named: folder.named.clone(),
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
        report
            .edited
            .push(edited_entry(&lookups, &path, &old, &found, settings));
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
                .push((folder.shown(&path), lookups.author(&path)));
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
    lookups: &Lookups<'_>,
    path: &str,
    old: &BaseFile,
    found: &Found,
    settings: &ExternalEditsSettings,
) -> Edited {
    let compared = old
        .seen
        .then(|| lookups.olds.get(&old.hash).zip(found.content.as_ref()))
        .flatten()
        .and_then(|(old, new)| block::diff(old, new));
    let fits = |diff: &block::Diff| {
        !block::generated(path, &settings.generated)
            && diff.lines <= settings.max_file_diff_lines
            && diff.text.len() <= settings.max_file_diff_bytes
    };
    Edited {
        path: lookups.folder.shown(path),
        by: lookups.author(path),
        hunks: compared.as_ref().map(|diff| diff.hunks),
        diff: compared.filter(fits).map(|diff| diff.text),
    }
}

/// As pastas que a thread varre, como o turno de provider as guarda.
pub fn for_turn(inner: &Inner, turn: &Turn, scope: &ThreadScope) -> Arc<ExternalEdits> {
    Arc::new(ExternalEdits::new(
        inner,
        turn.thread_id,
        Some(turn.id),
        scope,
    ))
}
