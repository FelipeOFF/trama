//! A leitura das threads pelo CLI do Delta e o relatório da prévia (L129): o que entraria no
//! Trama e o que fica de fora, com o motivo.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use trama_core::Timestamp;

use super::agents::{AcpAgent, AgentMap};
use super::comments::CommentsLeft;
use super::convert;
use super::formats::{
    Harness, ListPage, ListedThread, ModelRef, ShowFull, ShowOutput, ThreadData, ThreadTree,
};
use super::import::Unlinked;
use super::links::{Family, Relatives};
use super::{CliOutput, DeltaCli, DeltaImportError};

/// O erro do Delta para uma thread cujo conteúdo não está no disco.
const UNLOADABLE: &str = "holds no deltas for timeline";

/// O que o import não traz do Delta, com o motivo (#179).
pub const LEFT_OUT: [LeftOut; 7] = [
    LeftOut {
        what: "uso e custo",
        why: "o Delta só guarda o agregado diário, e inventar registros quebraria o tracking_since",
    },
    LeftOut {
        what: "colaboradores e share",
        why: "dependem da conta e do servidor do Delta",
    },
    LeftOut {
        what: "versões de worktree",
        why: "as worktrees do Delta não vêm na cópia",
    },
    LeftOut {
        what: "notas de código",
        why: "o Trama não tem onde guardá-las",
    },
    LeftOut {
        what: "timelines e reverts",
        why: "entra só a linha do tempo atual de cada thread",
    },
    LeftOut {
        what: "segredos redigidos",
        why: "o Delta não exporta o valor redigido",
    },
    LeftOut {
        what: "drafts",
        why: "o rascunho do compositor não é uma mensagem enviada",
    },
];

/// Uma parte do Delta que o import não traz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeftOut {
    pub what: &'static str,
    pub why: &'static str,
}

/// O que o CLI do Delta devolveu de todas as threads da cópia, e os bytes das imagens lidos da
/// cópia do banco (L125).
#[derive(Debug, Clone, Default)]
pub struct Export {
    pub threads: Vec<ExportedThread>,
    /// Os bytes de cada imagem, pelo `oid` em hex.
    pub blobs: BTreeMap<String, Vec<u8>>,
    /// Por que a cópia do banco não deu os bytes, quando não deu.
    pub images_error: Option<String>,
}

impl Export {
    /// Os `oid` das imagens das threads lidas.
    pub fn image_oids(&self) -> BTreeSet<String> {
        self.threads
            .iter()
            .filter_map(|thread| thread.content.as_ref().ok())
            .flat_map(|content| content.data.image_blobs())
            .map(|(_, oid)| oid)
            .collect()
    }

    /// Lê da cópia do banco os bytes das imagens das threads; uma falha deixa as imagens de fora,
    /// com o motivo, sem parar a importação.
    pub fn read_images(&mut self, database: &std::path::Path) {
        let oids = self.image_oids();
        if oids.is_empty() {
            return;
        }
        match trama_db::read_delta_blobs(database, oids.iter().map(String::as_str)) {
            Ok(blobs) => self.blobs = blobs,
            Err(error) => {
                self.images_error = Some(format!(
                    "não foi possível ler as imagens em {}: {error}",
                    database.display()
                ));
            }
        }
    }
}

/// Uma thread do `thread list` e o conteúdo dela, ou o motivo de ficar de fora.
#[derive(Debug, Clone)]
pub struct ExportedThread {
    pub listed: ListedThread,
    pub content: Result<ThreadContent, SkipReason>,
}

/// O conteúdo de uma thread: `data`, `show --format full` e a árvore.
///
/// Os comentários saem do `comment_set` do `data`: o `show --format comments` do Delta real não
/// imprime JSON.
#[derive(Debug, Clone)]
pub struct ThreadContent {
    pub data: ThreadData,
    pub show: ShowFull,
    pub tree: Vec<ThreadTree>,
}

/// Por que uma thread fica de fora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// O `buffer` vazio e nenhum segmento.
    Empty,
    /// O Delta não carrega a thread: o conteúdo não está no disco.
    Unloadable(String),
    /// Outra falha do CLI ou um formato que o Trama não lê.
    Failed(String),
}

impl SkipReason {
    /// O código do motivo no JSON.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Unloadable(_) => "unloadable",
            Self::Failed(_) => "failed",
        }
    }

    /// O motivo para a pessoa.
    pub fn describe(&self) -> String {
        match self {
            Self::Empty => "thread vazia, sem mensagens".to_owned(),
            Self::Unloadable(message) => format!("o Delta não carrega a thread: {message}"),
            Self::Failed(message) => format!("o Delta não leu a thread: {message}"),
        }
    }
}

impl ThreadContent {
    /// O agente do Trama de uma thread de agente ACP, ou por que ela entra somente leitura.
    pub(super) fn acp_agent(&self, agents: &AgentMap) -> Option<AcpAgent> {
        match self.data.harness() {
            Harness::Acp { agent_id } => Some(agents.resolve(agent_id.as_deref())),
            Harness::Delta => None,
        }
    }

    /// Os comentários que ficam de fora: os da conversão, ou, quando o `data` não traz nenhum,
    /// os que o `show` lista.
    pub(super) fn comments_left(&self, converted: CommentsLeft) -> CommentsLeft {
        if self
            .data
            .comment_set
            .as_ref()
            .is_some_and(|comments| !comments.comments.is_empty())
        {
            return converted;
        }
        CommentsLeft {
            unreadable: self.show.comments.len(),
            ..CommentsLeft::default()
        }
    }
}

/// Lê todas as threads da cópia pelo CLI do Delta.
///
/// Uma falha no `thread list` para tudo; a de uma thread a deixa de fora, com o motivo.
pub fn export<C: DeltaCli + ?Sized>(cli: &C) -> Result<Export, DeltaImportError> {
    let threads = list_threads(cli)?
        .into_iter()
        .map(|listed| {
            let content = read_thread(cli, &listed.id)?;
            Ok(ExportedThread { listed, content })
        })
        .collect::<Result<_, DeltaImportError>>()?;
    Ok(Export {
        threads,
        ..Export::default()
    })
}

/// Todas as páginas do `thread list --json`.
fn list_threads<C: DeltaCli + ?Sized>(cli: &C) -> Result<Vec<ListedThread>, DeltaImportError> {
    let pages = read_pages(cli, &["thread", "list", "--json"], ListPage::into_parts)?;
    Ok(pages
        .map_err(|message| DeltaImportError::List { message })?
        .into_iter()
        .flatten()
        .collect())
}

/// O conteúdo de uma thread, ou o motivo de ela ficar de fora.
fn read_thread<C: DeltaCli + ?Sized>(
    cli: &C,
    id: &str,
) -> Result<Result<ThreadContent, SkipReason>, DeltaImportError> {
    let data =
        match read_json::<_, Value>(cli, &["thread", "data", id, "--json"])?.and_then(|value| {
            ThreadData::from_value(value).map_err(|error| {
                format!(
                    "a saída de `delta thread data {id} --json` não está no formato esperado: \
                     {error}"
                )
            })
        }) {
            Ok(data) => data,
            Err(message) => return Ok(Err(skip(message))),
        };
    if data.is_empty() {
        return Ok(Err(SkipReason::Empty));
    }
    let show: ShowOutput = match read_json(cli, &["thread", "show", id, "--format", "full"])? {
        Ok(show) => show,
        Err(message) => return Ok(Err(skip(message))),
    };
    let Some(show) = show.into_thread(id) else {
        return Ok(Err(SkipReason::Failed(format!(
            "a saída de `delta thread show --format full` não contém a thread {id}"
        ))));
    };
    let tree = match read_pages(
        cli,
        &["thread", "tree", id, "--json"],
        |page: ThreadTree| {
            let next = page.next_cursor();
            (page, next)
        },
    )? {
        Ok(tree) => tree,
        Err(message) => return Ok(Err(skip(message))),
    };
    Ok(Ok(ThreadContent {
        data: data.with_show(&show),
        show,
        tree,
    }))
}

fn read_pages<C: DeltaCli + ?Sized, T: DeserializeOwned, P>(
    cli: &C,
    command: &[&str],
    into_parts: impl Fn(T) -> (P, Option<String>),
) -> Result<Result<Vec<P>, String>, DeltaImportError> {
    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen = BTreeSet::new();
    loop {
        let mut args = command.to_vec();
        if let Some(cursor) = &cursor {
            args.extend(["--cursor", cursor]);
        }
        let page = match read_json(cli, &args)? {
            Ok(page) => page,
            Err(message) => return Ok(Err(message)),
        };
        let (page, next) = into_parts(page);
        pages.push(page);
        let Some(next) = next else {
            return Ok(Ok(pages));
        };
        if !seen.insert(next.clone()) {
            return Ok(Err(format!(
                "`delta {}` repetiu o cursor {next:?}",
                command.join(" ")
            )));
        }
        cursor = Some(next);
    }
}

/// Roda o comando e lê a saída como `T`; uma falha do CLI ou um JSON que não é `T` volta como a
/// mensagem.
fn read_json<C: DeltaCli + ?Sized, T: DeserializeOwned>(
    cli: &C,
    args: &[&str],
) -> Result<Result<T, String>, DeltaImportError> {
    Ok(match cli.run(args)? {
        CliOutput::Success(out) => serde_json::from_str(&out).map_err(|error| {
            format!(
                "a saída de `delta {}` não está no formato esperado: {error}",
                args.join(" ")
            )
        }),
        CliOutput::Failure(message) => Err(message),
    })
}

/// O motivo de uma falha do CLI: a thread que o Delta não carrega, ou outra falha.
fn skip(message: String) -> SkipReason {
    if message.contains(UNLOADABLE) {
        SkipReason::Unloadable(message)
    } else {
        SkipReason::Failed(message)
    }
}

/// O relatório da prévia, uma entrada por thread, na ordem do `thread list`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub entries: Vec<ReportEntry>,
    pub images_error: Option<String>,
}

/// Uma thread do relatório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportEntry {
    pub id: String,
    pub title: String,
    pub archived: bool,
    pub outcome: Outcome,
}

/// O que acontece com a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Import(Box<ThreadPreview>),
    Skip(SkipReason),
}

/// O que entraria de uma thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadPreview {
    /// As mensagens do `show`, da pessoa e do agente.
    pub messages: usize,
    pub harness: Harness,
    /// O agente do Trama de uma thread de agente ACP, ou por que ela entraria somente leitura.
    pub agent: Option<AcpAgent>,
    pub model: Option<ModelRef>,
    pub images: usize,
    pub comments: usize,
    pub left_out: super::import::LeftOutOfThread,
    /// A thread mãe, de um fork ou de uma subthread.
    pub parent: Option<String>,
    /// Se a thread é de um subagente da mãe.
    pub agent_spawned: bool,
    /// Os segmentos de cada variante do `data`.
    pub segments: BTreeMap<String, usize>,
}

/// As somas do relatório.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub threads: usize,
    pub import: usize,
    pub skip: usize,
    pub empty: usize,
    pub unloadable: usize,
    pub failed: usize,
    pub messages: usize,
    pub images: usize,
    pub comments: usize,
}

impl Report {
    /// O relatório das threads lidas, com só o Claude Agent entre os agentes ACP do Trama.
    pub fn of(export: &Export) -> Self {
        Self::with_agents(export, &AgentMap::default())
    }

    /// O relatório das threads lidas, com os agentes ACP que o Trama roda.
    pub fn with_agents(export: &Export, agents: &AgentMap) -> Self {
        let family = Family::of(export);
        let mut entries: Vec<ReportEntry> =
            export
                .threads
                .iter()
                .map(|thread| ReportEntry {
                    id: thread.listed.id.clone(),
                    title: thread.listed.title(),
                    archived: thread.listed.archived,
                    outcome: match thread.content.as_ref().map_err(Clone::clone).and_then(
                        |content| {
                            preview(&thread.listed.id, content, &family, &export.blobs, agents)
                        },
                    ) {
                        Ok(preview) => Outcome::Import(Box::new(preview)),
                        Err(reason) => Outcome::Skip(reason),
                    },
                })
                .collect();
        let entering: BTreeSet<String> = entries
            .iter()
            .filter(|entry| matches!(entry.outcome, Outcome::Import(_)))
            .map(|entry| entry.id.clone())
            .collect();
        for entry in &mut entries {
            let Outcome::Import(preview) = &mut entry.outcome else {
                continue;
            };
            if let Some(parent) = family.parent(&entry.id)
                && !entering.contains(&parent.id)
            {
                preview.left_out.unlinked = Some(Unlinked {
                    parent: parent.clone(),
                    reason: "a mãe não entraria no Trama".to_owned(),
                });
            }
        }
        Self {
            entries,
            images_error: export.images_error.clone(),
        }
    }

    /// As somas das threads.
    pub fn totals(&self) -> Totals {
        let mut totals = Totals {
            threads: self.entries.len(),
            ..Totals::default()
        };
        for entry in &self.entries {
            match &entry.outcome {
                Outcome::Import(preview) => {
                    totals.import += 1;
                    totals.messages += preview.messages;
                    totals.images += preview.images;
                    totals.comments += preview.comments;
                }
                Outcome::Skip(reason) => {
                    totals.skip += 1;
                    match reason {
                        SkipReason::Empty => totals.empty += 1,
                        SkipReason::Unloadable(_) => totals.unloadable += 1,
                        SkipReason::Failed(_) => totals.failed += 1,
                    }
                }
            }
        }
        totals
    }

    /// O relatório em JSON, como o `thread import conductor` do Delta: uma linha por thread e uma
    /// com os totais e o que o import não traz.
    pub fn json_lines(&self) -> Vec<Value> {
        let mut lines: Vec<Value> = self.entries.iter().map(entry_json).collect();
        let totals = self.totals();
        lines.push(json!({
            "totals": {
                "threads": totals.threads,
                "import": totals.import,
                "skip": totals.skip,
                "empty": totals.empty,
                "unloadable": totals.unloadable,
                "failed": totals.failed,
                "messages": totals.messages,
                "images": totals.images,
                "comments": totals.comments,
            },
            "not_imported": LEFT_OUT
                .iter()
                .map(|left| json!({"what": left.what, "why": left.why}))
                .collect::<Vec<_>>(),
            "images_error": self.images_error,
            "dry_run": true,
        }));
        lines
    }
}

/// A linha JSON de uma thread.
fn entry_json(entry: &ReportEntry) -> Value {
    let mut line = json!({
        "thread": entry.id,
        "title": entry.title,
        "archived": entry.archived,
    });
    let fields = match &entry.outcome {
        Outcome::Import(preview) => {
            let (agent, agent_id) = match &preview.harness {
                Harness::Delta => ("Delta", None),
                Harness::Acp { agent_id } => ("Acp", agent_id.as_deref()),
            };
            json!({
                "status": "import",
                "messages": preview.messages,
                "agent": agent,
                "agent_id": agent_id,
                "model": preview.model,
                "images": preview.images,
                "comments": preview.comments,
                "left_out": preview.left_out.json(),
                "parent": preview.parent,
                "agent_spawned": preview.agent_spawned,
                "segments": preview.segments,
                "acp": preview.agent.as_ref().map(AcpAgent::json),
            })
        }
        Outcome::Skip(reason) => json!({
            "status": "skip",
            "reason": reason.code(),
            "detail": reason.describe(),
        }),
    };
    if let (Some(line), Value::Object(fields)) = (line.as_object_mut(), fields) {
        line.extend(fields);
    }
    line
}

/// O que entraria da thread `id`.
fn preview(
    id: &str,
    content: &ThreadContent,
    family: &Family,
    blobs: &BTreeMap<String, Vec<u8>>,
    agents: &AgentMap,
) -> Result<ThreadPreview, SkipReason> {
    let converted = convert::thread_among(
        &content.data,
        Timestamp::from_millis(0),
        blobs,
        Relatives::new(family, id, None),
    );
    if converted.turns.is_empty() {
        return Err(SkipReason::Empty);
    }
    let left_out = super::import::LeftOutOfThread {
        segments: converted.left_out,
        images: converted.images_left,
        comments: content.comments_left(converted.comments_left),
        unlinked: None,
    };
    let mut images = 0;
    let mut comments = 0;
    for addition in &converted.additions {
        match addition {
            trama_db::ImportedAddition::Image { .. } => images += 1,
            trama_db::ImportedAddition::Comments {
                comments: count, ..
            } => comments += count,
            trama_db::ImportedAddition::ToolCall { .. } => {}
        }
    }
    let parent = family.parent(id);
    let agent = content.acp_agent(agents);
    let model = agent.as_ref().map_or_else(
        || content.data.model(),
        |agent| {
            let model = super::agents::model(agent, content.data.acp_model());
            Some(ModelRef {
                provider: model.provider_id,
                model: model.model_id,
            })
        },
    );
    Ok(ThreadPreview {
        messages: content.show.messages.len(),
        harness: content.data.harness(),
        agent,
        model,
        images,
        comments,
        parent: parent.map(|parent| parent.id.clone()),
        agent_spawned: parent.is_some_and(|parent| parent.agent_spawned),
        segments: content.data.segment_counts(),
        left_out,
    })
}
