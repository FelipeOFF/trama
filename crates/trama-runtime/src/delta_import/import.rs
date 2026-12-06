//! A gravação das threads do Delta no Trama, do motor dele (#192) e dos agentes ACP (#194), e o
//! relatório dela.
//!
//! Cada thread lida vira uma thread do Trama no checkout de destino, marcada com a tag "Delta",
//! como a referência marca com "Conductor" as threads do `thread import conductor`. A thread
//! guarda o id que tinha no Delta, e cada segmento uma chave estável: rodar de novo não muda
//! nada, e uma thread que cresceu recebe só os segmentos novos. O relatório tem uma linha por
//! thread, importada, atualizada, sem mudança ou pulada com o motivo, e uma com os totais.
//!
//! As imagens entram como assets da thread, com os bytes lidos da cópia do banco do Delta, e os
//! comentários como comentários do Trama (#193); cada um com a própria chave, então uma thread
//! importada antes deles os recebe numa importação seguinte.
//!
//! Depois de gravar as threads, o import liga cada filha à mãe (#195, L128): a de um subagente
//! vira subagente nativo da mãe, e as outras, forks. As filhas entram antes das mães, para a
//! mensagem de um subagente e a tool que o abriu apontarem a thread dele no Trama. Uma mãe que
//! entra depois da filha, nesta ou noutra execução, liga do mesmo jeito, e ligar de novo não muda
//! nada.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use trama_core::{CheckoutId, ImageBlock, TagColor, ThreadId, ThreadMetadata, Timestamp};
use trama_db::{ImportOutcome, Imported, ImportedThread};

use trama_db::{ImportedLink, LinkOutcome, LinkRefusal};

use super::agents::{self, AcpAgent, AgentMap};
use super::comments::CommentsLeft;
use super::convert::{self, Converted, ImagesLeft};
use super::formats::ListedThread;
use super::links::{Family, Parent, Relatives};
use super::{DeltaImportError, Export, ExportedThread, LEFT_OUT, SkipReason, ThreadContent};
use crate::{CancellationToken, Runtime};

/// O app de origem que as threads importadas guardam.
pub const SOURCE: &str = "delta";
/// A tag das threads importadas do Delta, criada uma vez.
pub const TAG: &str = "Delta";
/// A cor da tag, quando o import a cria.
pub const TAG_COLOR: TagColor = TagColor::Purple;

/// Onde as threads novas entram: o checkout e, num membro de um workspace virtual, o membro
/// principal (K35).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub checkout: CheckoutId,
    pub primary: Option<CheckoutId>,
}

/// O relatório da importação, uma entrada por thread, na ordem do `thread list`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub entries: Vec<ImportEntry>,
    /// A primeira falha ao ler ou gravar as imagens.
    pub images_error: Option<String>,
}

/// Uma thread do relatório da importação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportEntry {
    pub id: String,
    pub title: String,
    pub archived: bool,
    pub status: ImportStatus,
    /// O que a thread tem e ainda não entra.
    pub left_out: LeftOutOfThread,
    /// O agente do Trama de uma thread de agente ACP, ou por que ela entra somente leitura.
    pub agent: Option<AcpAgent>,
    /// A mãe da thread no Delta, de um fork ou de um subagente.
    pub parent: Option<Parent>,
    /// A ligação com a mãe no Trama, quando ela entrou.
    pub link: Option<Linked>,
}

/// A ligação de uma thread com a mãe no Trama (#195).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Linked {
    /// A mãe no Trama.
    pub parent: ThreadId,
    /// Se a ligação é desta importação.
    pub new: bool,
}

/// O que aconteceu com a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    /// Entrou como thread nova.
    Imported(Imported),
    /// Já estava no Trama e recebeu segmentos novos.
    Updated(Imported),
    /// Já estava no Trama e não tem nada novo.
    Unchanged(ThreadId),
    /// Ficou de fora, com o motivo.
    Skipped(Skipped),
}

/// Por que uma thread ficou de fora da importação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    /// A leitura pelo CLI do Delta a deixou de fora (L129).
    Export(SkipReason),
    /// O Trama não conseguiu gravar a thread.
    Write(String),
}

impl Skipped {
    /// O código do motivo no JSON.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Export(reason) => reason.code(),
            Self::Write(_) => "write_failed",
        }
    }

    /// O motivo para a pessoa.
    pub fn describe(&self) -> String {
        match self {
            Self::Export(reason) => reason.describe(),
            Self::Write(message) => format!("o Trama não gravou a thread: {message}"),
        }
    }
}

/// O que uma thread tem e esta importação ainda não traz.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeftOutOfThread {
    /// Os segmentos de cada variante sem suporte ainda.
    pub segments: BTreeMap<String, usize>,
    /// As imagens que ficam de fora, pelo motivo.
    pub images: ImagesLeft,
    /// Os comentários que ficam de fora, pelo motivo.
    pub comments: CommentsLeft,
    /// A ligação com a mãe que não entra, com o motivo.
    pub unlinked: Option<Unlinked>,
}

/// A ligação de uma thread com a mãe que não entra no Trama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlinked {
    pub parent: Parent,
    pub reason: String,
}

impl LeftOutOfThread {
    /// Se a thread não deixa nada de fora.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
            && self.images.is_empty()
            && self.comments.is_empty()
            && self.unlinked.is_none()
    }

    /// O que fica de fora, numa frase para a pessoa.
    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = self
            .segments
            .iter()
            .map(|(variant, count)| match convert::left_out_reason(variant) {
                Some(why) => format!("{count} {variant} ({why})"),
                None => format!("{count} {variant}"),
            })
            .collect();
        parts.extend(self.images.describe());
        parts.extend(self.comments.describe());
        if let Some(unlinked) = &self.unlinked {
            parts.push(format!(
                "a ligação de {} com {}: {}",
                unlinked.parent.kind(),
                unlinked.parent.id,
                unlinked.reason
            ));
        }
        parts.join(", ")
    }

    pub(super) fn json(&self) -> Value {
        let reasons: BTreeMap<&str, &str> = self
            .segments
            .keys()
            .filter_map(|variant| Some((variant.as_str(), convert::left_out_reason(variant)?)))
            .collect();
        json!({
            "segments": self.segments,
            "segment_reasons": reasons,
            "images": self.images.json(),
            "comments": self.comments.json(),
            "unlinked": self.unlinked.as_ref().map(|unlinked| json!({
                "parent": unlinked.parent.id,
                "kind": unlinked.parent.code(),
                "reason": unlinked.reason,
            })),
        })
    }
}

/// As somas do relatório da importação.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportTotals {
    pub threads: usize,
    pub imported: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub skipped: usize,
    /// Os turnos criados.
    pub turns: usize,
    /// Os segmentos que entraram.
    pub segments: usize,
    /// Os segmentos de cada variante sem suporte, quando o conteúdo foi lido.
    pub left_out: BTreeMap<String, usize>,
    /// As imagens e os comentários que entraram.
    pub images: usize,
    pub comments: usize,
    /// As imagens e os comentários que ficaram de fora.
    pub images_left: ImagesLeft,
    pub comments_left: CommentsLeft,
    /// As filhas ligadas à mãe no Trama, e as que esta importação ligou.
    pub links: usize,
    pub linked: usize,
    /// As threads que entram soltas, sem a ligação com a mãe.
    pub unlinked: usize,
}

/// Grava as threads lidas no Trama, uma transação por thread, e devolve o relatório.
///
/// As threads que a leitura deixou de fora ficam de fora; a falha de uma thread não para as
/// outras. Uma thread de agente ACP continua no agente do Trama que as settings do workspace de
/// destino declaram, ou entra somente leitura ([`AgentMap`]).
pub async fn import(
    runtime: &Runtime,
    export: &Export,
    target: Target,
    cancel: &CancellationToken,
) -> Result<ImportReport, DeltaImportError> {
    let agents = target_agents(runtime, target.checkout).await?;
    let mut trama = runtime
        .inner
        .db
        .run(|db| db.imported_threads(SOURCE))
        .await?;
    let family = Family::with_imported(export, trama.keys().map(String::as_str));
    let now = Timestamp::from_millis(runtime.local_now().timestamp().as_millisecond());
    let mut entries: Vec<Option<ImportEntry>> = vec![None; export.threads.len()];
    let mut images_error = export.images_error.clone();
    // The children first, so a parent's messages from them and its spawn tools name their
    // threads in the Trama.
    let mut order: Vec<usize> = (0..export.threads.len()).collect();
    order.sort_by_cached_key(|&index| {
        std::cmp::Reverse(family.depth(&export.threads[index].listed.id))
    });
    for index in order {
        if cancel.is_cancelled() {
            return Err(DeltaImportError::Cancelled);
        }
        let thread = &export.threads[index];
        let context = Context {
            family: &family,
            trama: &trama,
            target,
            now,
            agents: &agents,
        };
        let (entry, error) = import_one(runtime, export, thread, &context).await;
        if let Some(id) = entry.status.thread() {
            trama.insert(entry.id.clone(), id);
        }
        entries[index] = Some(entry);
        images_error = images_error.or(error);
    }
    if cancel.is_cancelled() {
        return Err(DeltaImportError::Cancelled);
    }
    let mut entries: Vec<ImportEntry> = entries.into_iter().flatten().collect();
    entries.extend(tree_only_entries(&entries, &family, &trama));
    for entry in &mut entries {
        link(runtime, entry, &trama).await;
    }
    Ok(ImportReport {
        entries,
        images_error,
    })
}

/// Filhas já importadas que a árvore conhece, mesmo se ficaram fora do `thread list` atual.
fn tree_only_entries(
    entries: &[ImportEntry],
    family: &Family,
    trama: &BTreeMap<String, ThreadId>,
) -> Vec<ImportEntry> {
    let listed: BTreeSet<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
    family
        .tree_children()
        .filter_map(|(id, title, archived, parent)| {
            if listed.contains(id) {
                return None;
            }
            Some(ImportEntry {
                id: id.to_owned(),
                title: title.to_owned(),
                archived,
                status: ImportStatus::Unchanged(*trama.get(id)?),
                left_out: LeftOutOfThread::default(),
                agent: None,
                parent: Some(parent.clone()),
                link: None,
            })
        })
        .collect()
}

/// Liga a thread que entrou à mãe dela no Trama, ou diz por que a ligação fica de fora.
async fn link(runtime: &Runtime, entry: &mut ImportEntry, trama: &BTreeMap<String, ThreadId>) {
    let (Some(parent), Some(&child)) = (entry.parent.clone(), trama.get(&entry.id)) else {
        return;
    };
    let unlinked = |reason: String| Unlinked {
        parent: parent.clone(),
        reason,
    };
    let Some(&mother) = trama.get(&parent.id) else {
        entry.left_out.unlinked = Some(unlinked("a mãe não entrou no Trama".to_owned()));
        return;
    };
    let link = if parent.agent_spawned {
        ImportedLink::Subagent {
            profile: crate::subagent_profiles::WORKER.to_owned(),
        }
    } else {
        ImportedLink::Fork
    };
    let outcome = runtime
        .inner
        .db
        .run(move |db| db.link_imported_thread(child, mother, &link))
        .await;
    match outcome {
        Ok(LinkOutcome::Linked | LinkOutcome::Unchanged) => {
            let new = matches!(outcome, Ok(LinkOutcome::Linked));
            entry.link = Some(Linked {
                parent: mother,
                new,
            });
            if new {
                for thread in [mother, child] {
                    runtime
                        .inner
                        .events
                        .send(crate::InstanceEvent::ThreadChanged { thread });
                }
            }
        }
        Ok(LinkOutcome::Refused(refusal)) => {
            entry.left_out.unlinked = Some(unlinked(
                match refusal {
                    LinkRefusal::OtherParent => "a thread já está ligada a outra no Trama",
                    LinkRefusal::OtherWorkspace => "a mãe está noutro workspace do Trama",
                    LinkRefusal::OtherCheckout => "a filha e a mãe usam checkouts diferentes",
                    LinkRefusal::Cycle => "a mãe é a própria thread ou uma filha dela",
                }
                .to_owned(),
            ));
        }
        Err(error) => {
            entry.left_out.unlinked =
                Some(unlinked(format!("o Trama não gravou a ligação: {error}")));
        }
    }
}

/// Os agentes ACP das settings que valem no checkout de destino.
async fn target_agents(
    runtime: &Runtime,
    checkout: CheckoutId,
) -> Result<AgentMap, crate::RuntimeError> {
    let inner = &runtime.inner;
    let root = inner
        .db
        .run(move |db| {
            let workspace = db.checkout(checkout)?.workspace_id;
            db.workspace_root(workspace)
        })
        .await?;
    let settings = inner.live_settings(root.as_deref())?;
    Ok(AgentMap::from_settings(&settings))
}

/// O que vale para todas as threads de uma importação.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Quem é filha de quem.
    pub family: &'a Family,
    /// As threads do Trama das threads do Delta que já entraram.
    pub trama: &'a BTreeMap<String, ThreadId>,
    pub target: Target,
    pub now: Timestamp,
    pub agents: &'a AgentMap,
}

/// Grava uma thread e os assets das imagens dela.
async fn import_one(
    runtime: &Runtime,
    export: &Export,
    thread: &ExportedThread,
    context: &Context<'_>,
) -> (ImportEntry, Option<String>) {
    let mut title = thread.listed.title();
    let mut images_error = None;
    let mut agent = None;
    let (status, left_out) = match plan(thread, context, &export.blobs) {
        Err(skipped) => (ImportStatus::Skipped(skipped), LeftOutOfThread::default()),
        Ok(planned) if planned.thread.turns.is_empty() => (
            ImportStatus::Skipped(Skipped::Export(SkipReason::Empty)),
            planned.left_out,
        ),
        Ok(Planned {
            thread: imported,
            mut left_out,
            assets,
            agent: acp,
        }) => {
            agent = acp;
            if let Some(name) = &imported.title {
                title.clone_from(name);
            }
            let status = match store(runtime, imported, assets).await {
                Ok((outcome, (images, read_only))) => {
                    if let Some(agent) = &mut agent {
                        agent.use_stored_refusal(read_only);
                    }
                    left_out.images.unwritten += images.failed;
                    images_error = images.first_error;
                    match outcome {
                        ImportOutcome::Created(imported) => ImportStatus::Imported(imported),
                        ImportOutcome::Updated(imported) => ImportStatus::Updated(imported),
                        ImportOutcome::Unchanged(thread) => ImportStatus::Unchanged(thread),
                    }
                }
                Err(error) => ImportStatus::Skipped(Skipped::Write(error.to_string())),
            };
            (status, left_out)
        }
    };
    let entry = ImportEntry {
        id: thread.listed.id.clone(),
        title,
        archived: thread.listed.archived,
        status,
        left_out,
        agent,
        parent: context.family.parent(&thread.listed.id).cloned(),
        link: None,
    };
    (entry, images_error)
}

#[derive(Default)]
struct ImageWrites {
    failed: usize,
    first_error: Option<String>,
}

async fn store(
    runtime: &Runtime,
    thread: ImportedThread,
    assets: Vec<(ImageBlock, Vec<u8>)>,
) -> Result<(ImportOutcome, (ImageWrites, Option<String>)), crate::RuntimeError> {
    let instance = runtime.instance().clone();
    let assets: BTreeMap<_, _> = assets
        .into_iter()
        .map(|(image, bytes)| (image.asset, bytes))
        .collect();
    runtime
        .store_import(move |db| {
            let mut images = ImageWrites::default();
            let (outcome, read_only) = db.import_thread_with_refusal(&thread, |id, image| {
                let result = crate::assets::file(&instance, id, &image.asset)
                    .map_err(|error| error.to_string())
                    .and_then(|path| {
                        let bytes = assets
                            .get(&image.asset)
                            .ok_or_else(|| "bytes ausentes".to_owned())?;
                        crate::assets::write_once(&path, bytes).map_err(|error| error.to_string())
                    });
                if let Err(error) = result {
                    images.failed += 1;
                    images.first_error.get_or_insert_with(|| {
                        format!("não foi possível gravar a imagem {}: {error}", image.asset)
                    });
                    return false;
                }
                true
            })?;
            Ok((outcome, (images, read_only)))
        })
        .await
}

impl ImportStatus {
    /// A thread do Trama, quando a thread entrou ou já estava lá.
    pub const fn thread(&self) -> Option<ThreadId> {
        match self {
            Self::Imported(imported) | Self::Updated(imported) => Some(imported.thread),
            Self::Unchanged(thread) => Some(*thread),
            Self::Skipped(_) => None,
        }
    }
}

/// O que uma thread do Delta vira no Trama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub thread: ImportedThread,
    /// O que fica de fora dela.
    pub left_out: LeftOutOfThread,
    /// Os bytes de cada imagem que entra, para os assets da thread.
    pub assets: Vec<(ImageBlock, Vec<u8>)>,
    /// O agente do Trama de uma thread de agente ACP, ou por que ela entra somente leitura.
    pub agent: Option<AcpAgent>,
}

/// A thread do Trama que a thread do Delta vira, com as imagens de `blobs` (os bytes por `oid`),
/// e o que fica de fora dela; ou o motivo de ela toda ficar de fora.
///
/// A thread de um agente ACP (L127) fica com os turnos no agente do Trama que a continua, ou no
/// id do agente do Delta quando o Trama não o roda, e ganha no fim o turno do aviso da sessão
/// nova ou do somente leitura.
pub fn plan(
    thread: &ExportedThread,
    context: &Context<'_>,
    blobs: &BTreeMap<String, Vec<u8>>,
) -> Result<Planned, Skipped> {
    let Context {
        family,
        trama,
        target,
        now,
        agents,
    } = *context;
    let content = thread
        .content
        .as_ref()
        .map_err(|reason| Skipped::Export(reason.clone()))?;
    let listed = &thread.listed;
    let created_at = listed
        .created_at_utc
        .as_deref()
        .and_then(|text| text.parse::<jiff::Timestamp>().ok())
        .map_or(now, |time| Timestamp::from_millis(time.as_millisecond()));
    let agent = content.acp_agent(agents);
    let Converted {
        mut turns,
        left_out,
        additions,
        assets,
        images_left,
        comments_left,
    } = convert::thread_with_agent(
        &content.data,
        created_at,
        blobs,
        agent.as_ref(),
        Relatives::new(family, &listed.id, Some(trama)),
    );
    if let Some(agent) = &agent
        && let Some(last) = turns.iter().map(|turn| turn.finished_at).max()
    {
        let model = agents::model(agent, content.data.acp_model());
        turns.push(agent.notice_turn(model, last));
    }
    let left = LeftOutOfThread {
        segments: left_out,
        images: images_left,
        comments: content.comments_left(comments_left),
        unlinked: None,
    };
    let imported = ImportedThread {
        source: SOURCE.to_owned(),
        source_id: listed.id.clone(),
        checkout: target.checkout,
        primary: target.primary,
        title: title(listed, content),
        archived: listed.archived,
        created_at,
        metadata: metadata(listed, content),
        tag: Some((TAG.to_owned(), TAG_COLOR)),
        turns,
        additions,
        read_only: agent.as_ref().and_then(|agent| agent.read_only.clone()),
    };
    Ok(Planned {
        thread: imported,
        left_out: left,
        assets,
        agent,
    })
}

/// O título: o nome da thread, ou o título que o Delta gerou.
fn title(listed: &ListedThread, content: &ThreadContent) -> Option<String> {
    let generated = content
        .data
        .search_summary
        .as_ref()
        .and_then(|summary| summary.generated_title.clone());
    [
        listed.name.clone(),
        content.data.name.clone(),
        listed.generated_title.clone(),
        generated,
    ]
    .into_iter()
    .flatten()
    .map(|title| title.trim().to_owned())
    .find(|title| !title.is_empty())
}

/// O resumo, as keywords e os intents que o Delta gerou, do `thread list` ou do `data`.
fn metadata(listed: &ListedThread, content: &ThreadContent) -> Option<ThreadMetadata> {
    let search = content.data.search_summary.clone().unwrap_or_default();
    let pick = |first: &[String], second: Vec<String>| {
        if first.is_empty() {
            second
        } else {
            first.to_vec()
        }
    };
    let metadata = ThreadMetadata {
        summary: listed
            .summary
            .clone()
            .or(search.summary)
            .unwrap_or_default(),
        keywords: pick(&listed.keywords, search.keywords),
        intents: pick(&listed.intents, search.intents),
    };
    (metadata != ThreadMetadata::default()).then_some(metadata)
}

impl ImportReport {
    /// As somas das threads.
    pub fn totals(&self) -> ImportTotals {
        let mut totals = ImportTotals {
            threads: self.entries.len(),
            ..ImportTotals::default()
        };
        for entry in &self.entries {
            let written = match &entry.status {
                ImportStatus::Imported(imported) => {
                    totals.imported += 1;
                    Some(imported)
                }
                ImportStatus::Updated(imported) => {
                    totals.updated += 1;
                    Some(imported)
                }
                ImportStatus::Unchanged(_) => {
                    totals.unchanged += 1;
                    None
                }
                ImportStatus::Skipped(_) => {
                    totals.skipped += 1;
                    None
                }
            };
            if let Some(imported) = written {
                totals.turns += imported.turns;
                totals.segments += imported.segments;
                totals.images += imported.images;
                totals.comments += imported.comments;
            }
            for (variant, count) in &entry.left_out.segments {
                *totals.left_out.entry(variant.clone()).or_insert(0) += count;
            }
            totals.images_left.add(&entry.left_out.images);
            totals.comments_left.add(&entry.left_out.comments);
            totals.links += usize::from(entry.link.is_some());
            totals.linked += usize::from(entry.link.is_some_and(|link| link.new));
            totals.unlinked += usize::from(entry.left_out.unlinked.is_some());
        }
        totals
    }

    /// O relatório em JSON, como o `thread import conductor` do Delta: uma linha por thread e
    /// uma com os totais e o que o import não traz.
    pub fn json_lines(&self) -> Vec<Value> {
        let mut lines: Vec<Value> = self.entries.iter().map(entry_json).collect();
        let totals = self.totals();
        lines.push(json!({
            "totals": {
                "threads": totals.threads,
                "imported": totals.imported,
                "updated": totals.updated,
                "unchanged": totals.unchanged,
                "skipped": totals.skipped,
                "turns": totals.turns,
                "segments": totals.segments,
                "images": totals.images,
                "comments": totals.comments,
                "links": totals.links,
                "linked": totals.linked,
                "left_out": {
                    "segments": totals.left_out,
                    "images": totals.images_left.json(),
                    "comments": totals.comments_left.json(),
                    "unlinked": totals.unlinked,
                },
            },
            "images_error": self.images_error,
            "not_imported": LEFT_OUT
                .iter()
                .map(|left| json!({"what": left.what, "why": left.why}))
                .collect::<Vec<_>>(),
            "dry_run": false,
        }));
        lines
    }
}

/// A linha JSON de uma thread.
fn entry_json(entry: &ImportEntry) -> Value {
    let mut line = json!({
        "thread": entry.id,
        "title": entry.title,
        "archived": entry.archived,
    });
    let written = |status: &str, imported: &Imported| {
        json!({
            "status": status,
            "trama_thread": imported.thread.to_string(),
            "turns": imported.turns,
            "segments": imported.segments,
            "images": imported.images,
            "comments": imported.comments,
        })
    };
    let fields = match &entry.status {
        ImportStatus::Imported(imported) => written("imported", imported),
        ImportStatus::Updated(imported) => written("updated", imported),
        ImportStatus::Unchanged(thread) => json!({
            "status": "unchanged",
            "trama_thread": thread.to_string(),
            "turns": 0,
            "segments": 0,
            "images": 0,
            "comments": 0,
        }),
        ImportStatus::Skipped(skipped) => json!({
            "status": "skipped",
            "reason": skipped.code(),
            "detail": skipped.describe(),
        }),
    };
    if let (Some(line), Value::Object(fields)) = (line.as_object_mut(), fields) {
        line.extend(fields);
        if !matches!(entry.status, ImportStatus::Skipped(_)) || !entry.left_out.is_empty() {
            line.insert("left_out".to_owned(), entry.left_out.json());
        }
        if let Some(agent) = &entry.agent {
            line.insert("acp".to_owned(), agent.json());
        }
        if let Some(parent) = &entry.parent {
            line.insert(
                "parent".to_owned(),
                json!({
                    "thread": parent.id,
                    "kind": parent.code(),
                    "inherited_transcript_end": parent.inherited_end,
                    "trama_parent": entry.link.map(|link| link.parent.to_string()),
                    "linked": entry.link.map(|link| if link.new { "new" } else { "unchanged" }),
                }),
            );
        }
    }
    line
}
