//! A gravação das threads do motor do Delta no Trama (#192) e o relatório dela.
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

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_core::{CheckoutId, ImageBlock, TagColor, ThreadId, ThreadMetadata, Timestamp};
use trama_db::{ImportOutcome, Imported, ImportedThread};

use super::convert::{self, Converted};
use super::formats::ListedThread;
use super::report::{parent_of, parents};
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
    /// As imagens sem os bytes na cópia, de um tipo que os modelos não leem ou fora das
    /// mensagens da pessoa.
    pub images: usize,
    /// Os comentários sobre arquivos, sem trecho num texto importado ou nunca entregues.
    pub comments: usize,
    /// A mãe de um fork ou de um subagente: a thread entra solta, e a ligação vem no #195.
    pub parent: Option<String>,
    pub agent_spawned: bool,
}

impl LeftOutOfThread {
    pub(super) fn of(
        id: &str,
        content: &ThreadContent,
        parents: &BTreeMap<String, (String, bool)>,
    ) -> Self {
        let (parent, agent_spawned) = parent_of(id, content, parents);
        Self {
            segments: BTreeMap::new(),
            images: 0,
            comments: 0,
            parent,
            agent_spawned,
        }
    }

    /// Se a thread não deixa nada de fora.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty() && self.images == 0 && self.comments == 0 && self.parent.is_none()
    }

    /// O que fica de fora, numa frase para a pessoa.
    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = self
            .segments
            .iter()
            .map(|(variant, count)| format!("{count} {variant}"))
            .collect();
        if self.images > 0 {
            parts.push(format!(
                "{} imagem(ns) indisponíveis, de tipo sem suporte ou fora das mensagens da pessoa",
                self.images
            ));
        }
        if self.comments > 0 {
            parts.push(format!(
                "{} comentário(s) de arquivo, sem trecho no transcript ou não entregues",
                self.comments
            ));
        }
        if let Some(parent) = &self.parent {
            let kind = if self.agent_spawned {
                "subagente"
            } else {
                "fork"
            };
            parts.push(format!("a ligação de {kind} com {parent}, no #195"));
        }
        parts.join(", ")
    }

    pub(super) fn json(&self) -> Value {
        json!({
            "segments": self.segments,
            "images": self.images,
            "comments": self.comments,
            "parent": self.parent,
            "agent_spawned": self.agent_spawned,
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
    pub images_left: usize,
    pub comments_left: usize,
    /// As threads que entram soltas, sem a ligação com a mãe.
    pub unlinked: usize,
}

/// Grava as threads lidas no Trama, uma transação por thread, e devolve o relatório. As threads
/// de agentes ACP e as que a leitura deixou de fora ficam de fora; a falha de uma thread não para
/// as outras.
pub async fn import(
    runtime: &Runtime,
    export: &Export,
    target: Target,
    cancel: &CancellationToken,
) -> Result<ImportReport, DeltaImportError> {
    let parents = parents(export);
    let now = Timestamp::from_millis(runtime.local_now().timestamp().as_millisecond());
    let mut entries = Vec::with_capacity(export.threads.len());
    let mut images_error = export.images_error.clone();
    for thread in &export.threads {
        if cancel.is_cancelled() {
            return Err(DeltaImportError::Cancelled);
        }
        let (entry, error) = import_one(runtime, export, thread, &parents, target, now).await;
        entries.push(entry);
        images_error = images_error.or(error);
    }
    if cancel.is_cancelled() {
        return Err(DeltaImportError::Cancelled);
    }
    Ok(ImportReport {
        entries,
        images_error,
    })
}

/// Grava uma thread e os assets das imagens dela.
async fn import_one(
    runtime: &Runtime,
    export: &Export,
    thread: &ExportedThread,
    parents: &BTreeMap<String, (String, bool)>,
    target: Target,
    now: Timestamp,
) -> (ImportEntry, Option<String>) {
    let mut title = thread.listed.title();
    let mut images_error = None;
    let (status, left_out) = match plan(thread, parents, target, now, &export.blobs) {
        Err(skipped) => (ImportStatus::Skipped(skipped), LeftOutOfThread::default()),
        Ok(planned) if planned.thread.turns.is_empty() => (
            ImportStatus::Skipped(Skipped::Export(SkipReason::Empty)),
            planned.left_out,
        ),
        Ok(Planned {
            thread: imported,
            mut left_out,
            assets,
        }) => {
            if let Some(name) = &imported.title {
                title.clone_from(name);
            }
            let status = match store(runtime, imported, assets).await {
                Ok((outcome, images)) => {
                    left_out.images += images.failed;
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
) -> Result<(ImportOutcome, ImageWrites), crate::RuntimeError> {
    let instance = runtime.instance().clone();
    let assets: BTreeMap<_, _> = assets
        .into_iter()
        .map(|(image, bytes)| (image.asset, bytes))
        .collect();
    runtime
        .store_import(move |db| {
            let mut images = ImageWrites::default();
            let outcome = db.import_thread_with_images(&thread, |id, image| {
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
            Ok((outcome, images))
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
}

/// A thread do Trama que a thread do Delta vira, com as imagens de `blobs` (os bytes por `oid`),
/// e o que fica de fora dela; ou o motivo de ela toda ficar de fora.
pub fn plan(
    thread: &ExportedThread,
    parents: &BTreeMap<String, (String, bool)>,
    target: Target,
    now: Timestamp,
    blobs: &BTreeMap<String, Vec<u8>>,
) -> Result<Planned, Skipped> {
    let content = thread
        .content
        .as_ref()
        .map_err(|reason| Skipped::Export(reason.clone()))?;
    content.check_harness().map_err(Skipped::Export)?;
    let listed = &thread.listed;
    let created_at = listed
        .created_at_utc
        .as_deref()
        .and_then(|text| text.parse::<jiff::Timestamp>().ok())
        .map_or(now, |time| Timestamp::from_millis(time.as_millisecond()));
    let Converted {
        turns,
        left_out,
        additions,
        assets,
        images_left,
        comments_left,
    } = convert::thread(&content.data, created_at, blobs);
    let mut left = LeftOutOfThread::of(&listed.id, content, parents);
    left.segments = left_out;
    left.images = images_left;
    left.comments = content.comments_left(comments_left);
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
    };
    Ok(Planned {
        thread: imported,
        left_out: left,
        assets,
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
            totals.images_left += entry.left_out.images;
            totals.comments_left += entry.left_out.comments;
            totals.unlinked += usize::from(entry.left_out.parent.is_some());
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
                "left_out": {
                    "segments": totals.left_out,
                    "images": totals.images_left,
                    "comments": totals.comments_left,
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
    }
    line
}
