//! O título da thread (H19): a cada envio, um pedido em paralelo com o turno gera o título, o
//! resumo, as keywords e os intents da thread, e os grava nela.
//!
//! O pedido usa o modelo do envio; num provider sem pedido auxiliar, como a assinatura do
//! `ChatGPT` e os providers custom, usa o modelo padrão. Uma falha do pedido só fica no log: o
//! turno não depende dele. A thread de um agente externo, o Claude Agent ou um declarado nas
//! settings, não pede: o título vem do agente.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use tokio::sync::watch;
use tokio::task::{Id, JoinSet};
use trama_core::external::{ExternalBlock, ExternalContent, MessageKind};
use trama_core::{
    ContentBlock, Message, MessageId, ModelRef, Purpose, QueuedMessage, Role, ThreadId,
    ThreadMetadata, TurnId,
};
use trama_db::{Db, DbError, Transcript};
use trama_llm::Request;

use crate::agents;
use crate::auxiliary::{self, Origin};
use crate::compaction;
use crate::model::TurnModel;
use crate::runtime::Inner;
use crate::{RuntimeError, Settings};

/// O limite de saída do pedido: o JSON com o título, o resumo e as listas cabe com folga.
const TITLE_TOKENS: u32 = 2_048;

/// Quanto da conversa vai no pedido, em bytes do texto.
const CONVERSATION_LIMIT_BYTES: usize = 32 * 1024;

/// Quantos títulos de threads irmãs vão no pedido, das mais novas para as mais antigas.
const SIBLINGS: usize = 30;

/// O título tem até 7 palavras, e as listas, até 20 keywords e 6 intents.
const TITLE_WORDS: usize = 7;
const KEYWORDS: usize = 20;
const INTENTS: usize = 6;

const INSTRUCTIONS: &str = include_str!("thread_title/instructions.md");

/// O que o envio já sabe do modelo da thread.
#[derive(Debug, Clone)]
pub enum SentModel {
    /// O turno preparou o modelo, e o pedido usa o mesmo.
    Ready(TurnModel),
    /// O modelo do turno não ficou pronto, como sem credencial.
    Unusable,
    /// Ninguém preparou o modelo, como numa mensagem que foi para a fila.
    Unprepared,
}

/// The auxiliary requests under way in the runtime, beside the turns: the thread titles (H19)
/// and the turn summaries (#171), each set on its own.
#[derive(Debug, Default)]
pub struct AuxiliaryRequests {
    tasks: Mutex<TitleTasks>,
}

#[derive(Debug, Default)]
struct TitleTasks {
    running: JoinSet<()>,
    pending: HashMap<Id, (ThreadId, watch::Receiver<()>)>,
}

impl AuxiliaryRequests {
    /// Começa o pedido de título da thread que acabou de receber um envio no modelo `model`.
    pub fn start(&self, inner: Arc<Inner>, thread: ThreadId, model: ModelRef, sent: SentModel) {
        let redactions = inner.redactions();
        self.spawn(redactions, thread, async move {
            if let Err(error) = generate(&inner, thread, model, sent).await {
                tracing::warn!(%thread, %error, "failed to generate the thread title");
            }
        });
    }

    /// Runs the request of the thread, under the redaction of the runtime, until it ends or the
    /// last clone of the runtime goes.
    pub fn spawn(
        &self,
        redactions: trama_core::Redactions,
        thread: ThreadId,
        request: impl Future<Output = ()> + Send + 'static,
    ) {
        let mut tasks = self.lock();
        while let Some(result) = tasks.running.try_join_next_with_id() {
            let id = result.map_or_else(|error| error.id(), |(id, ())| id);
            tasks.pending.remove(&id);
        }
        let (done, finished) = watch::channel(());
        let task = tasks
            .running
            .spawn(crate::redaction::CURRENT.scope(redactions, async move {
                request.await;
                drop(done);
            }));
        tasks.pending.insert(task.id(), (thread, finished));
    }

    /// Espera os pedidos em andamento, inclusive os que começarem durante a espera.
    pub async fn wait(&self, thread: Option<ThreadId>) {
        loop {
            let pending: Vec<_> = self
                .lock()
                .pending
                .values()
                .filter(|(owner, done)| {
                    thread.is_none_or(|thread| thread == *owner) && done.has_changed().is_ok()
                })
                .map(|(_, done)| done.clone())
                .collect();
            if pending.is_empty() {
                return;
            }
            for mut done in pending {
                let _ = done.changed().await;
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TitleTasks> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Por que o pedido de título não gravou nada.
#[derive(Debug, thiserror::Error)]
enum Failed {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("{0}")]
    Request(String),
    #[error("the reply has no title in the expected JSON")]
    Reply,
}

async fn generate(
    inner: &Inner,
    thread: ThreadId,
    sent: ModelRef,
    known: SentModel,
) -> Result<(), Failed> {
    let material = inner.db.run(move |db| gather(db, thread)).await?;
    let settings = inner.live_settings(material.workspace_root.as_deref())?;
    if agents::external(&settings, &sent.provider_id).map_err(RuntimeError::from)? {
        tracing::debug!(%thread, "the agent of the thread gives its title");
        return Ok(());
    }
    let Some(model) = choose(inner, &settings, &sent, known).await? else {
        tracing::debug!(%thread, "no model accepts the thread title request");
        return Ok(());
    };
    let (title, metadata) = ask(inner, thread, &model, &material).await?;
    let request = material.request;
    let saved = inner
        .db
        .write(thread, move |db, version| {
            db.save_thread_metadata(thread, request, &title, &metadata, version)
        })
        .await?;
    if saved.is_none() {
        tracing::debug!(%thread, request, "a newer thread title request already saved");
    } else {
        inner
            .events
            .send(crate::InstanceEvent::ThreadChanged { thread });
    }
    Ok(())
}

/// Generates the thread's title, summary, keywords and intents again, on demand ("Regenerate
/// Title", #143), with the model of the thread's last turn, and returns the new title. A thread
/// with no turn yet, or one whose title comes from its agent, is refused.
pub async fn regenerate(inner: &Inner, thread: ThreadId) -> Result<String, RuntimeError> {
    let refused = |reason: &str| RuntimeError::TitleNotGenerated {
        thread,
        reason: reason.to_owned(),
    };
    let material = inner.db.run(move |db| gather(db, thread)).await?;
    let Some(sent) = &material.last_model else {
        return Err(refused("the thread has no conversation yet"));
    };
    let settings = inner.live_settings(material.workspace_root.as_deref())?;
    if sent.provider_id == crate::claude_agent::PROVIDER
        || agents::external(&settings, &sent.provider_id)?
    {
        return Err(refused("the agent of the thread gives its title"));
    }
    let failed = |error: Failed| match error {
        Failed::Runtime(error) => error,
        other => refused(&other.to_string()),
    };
    let model = choose(inner, &settings, sent, SentModel::Unprepared)
        .await
        .map_err(failed)?
        .ok_or_else(|| refused("no model accepts the title request"))?;
    let (title, metadata) = ask(inner, thread, &model, &material)
        .await
        .map_err(failed)?;
    let request = material.request;
    let kept = title.clone();
    let saved = inner
        .db
        .write(thread, move |db, version| {
            db.save_thread_metadata(thread, request, &kept, &metadata, version)
        })
        .await?;
    if saved.is_none() {
        return Err(refused(
            "the title was updated while the model was generating it",
        ));
    }
    inner
        .events
        .send(crate::InstanceEvent::ThreadChanged { thread });
    Ok(title)
}

/// O que o pedido leva da thread.
struct Material {
    /// O número do pedido, que decide quem grava quando dois terminam fora de ordem.
    request: u64,
    last_model: Option<ModelRef>,
    workspace_root: Option<PathBuf>,
    conversation: String,
    repositories: Vec<String>,
    siblings: Vec<String>,
}

/// Abre o pedido e lê o que ele leva: a conversa, com a fila no fim, os repositórios que a thread
/// enxerga e os títulos das outras threads do workspace.
///
/// O número é pedido antes da leitura: um pedido de número maior lê a thread depois de todo envio
/// de um pedido menor.
fn gather(db: &mut Db, thread: ThreadId) -> Result<Material, DbError> {
    let request = db.request_thread_metadata(thread)?;
    let transcript = db.load_transcript(thread)?;
    let workspace = transcript.thread.workspace_id;
    let last_model = transcript
        .turns
        .last()
        .map(|record| record.turn.model.clone());
    let conversation = conversation(&transcript, &db.queue(thread)?);
    let scope = db.thread_scope(thread)?;
    let repositories = scope
        .repositories
        .iter()
        .filter_map(|listed| name(&scope.root, &listed.repository.path))
        .collect();
    let siblings = db
        .list_threads(workspace, false)?
        .into_iter()
        .filter(|sibling| sibling.id != thread)
        .filter_map(|sibling| sibling.title)
        .take(SIBLINGS)
        .collect();
    Ok(Material {
        request,
        last_model,
        workspace_root: db.workspace_root(workspace)?,
        conversation,
        repositories,
        siblings,
    })
}

/// O nome do repositório: a última pasta do caminho dele, ou a da raiz quando ele é a raiz.
fn name(root: &Path, path: &Path) -> Option<String> {
    let dir = if path.as_os_str().is_empty() {
        root
    } else {
        path
    };
    dir.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// A conversa em texto, com quem disse cada trecho: o texto da pessoa e do agente e as tools que
/// o agente chamou, sem as saídas delas nem o raciocínio. As mensagens da fila vêm no fim.
pub fn conversation(transcript: &Transcript, queued: &[QueuedMessage]) -> String {
    let messages = transcript.turns.iter().flat_map(|record| &record.messages);
    let mut text = conversation_text(messages);
    for queued in queued {
        said(&mut text, "USER", &queued.content);
    }
    text
}

pub fn conversation_text<'a>(messages: impl Iterator<Item = &'a Message>) -> String {
    let mut text = String::new();
    for message in messages.filter(|message| !crate::checkout_path::is_block(&message.content)) {
        let speaker = match message.role {
            Role::User => "USER",
            Role::Assistant => "AGENT",
            Role::System => continue,
        };
        said(&mut text, speaker, &message.content);
    }
    text
}

fn said(text: &mut String, speaker: &str, content: &[ContentBlock]) {
    for block in content {
        match block {
            ContentBlock::Text { text: said } => {
                let _ = write!(text, "{speaker}: {said}\n\n");
            }
            ContentBlock::ToolUse { name, .. } => {
                let _ = write!(text, "{speaker}: [called the tool {name}]\n\n");
            }
            ContentBlock::Attachment(attachment) => {
                let _ = write!(text, "{speaker}: [attached {}]\n\n", attachment.name);
            }
            ContentBlock::Image(_) => {
                let _ = write!(text, "{speaker}: [an image]\n\n");
            }
            ContentBlock::Comments(comments) => {
                let _ = write!(text, "{speaker}: {}\n\n", comments.as_model_text());
            }
            ContentBlock::External(external) => external_said(text, speaker, external),
            ContentBlock::ToolResult { .. }
            | ContentBlock::Thinking(_)
            | ContentBlock::Hook(_)
            | ContentBlock::Settings(_)
            | ContentBlock::Cache(_)
            | ContentBlock::Machine(_) => {}
        }
    }
}

/// O bloco de um agente externo (ACP) na conversa: o texto das mensagens do agente e o nome das
/// tools que ele chamou, nunca a entrada, a saída ou o diff delas — o `as_text` as renderiza, e a
/// saída de tool não entra no pedido.
fn external_said(text: &mut String, speaker: &str, block: &ExternalBlock) {
    match block {
        ExternalBlock::Message(message) if message.kind == MessageKind::Agent => {
            for part in &message.content {
                if let ExternalContent::Text { text: said } = part {
                    let _ = write!(text, "{speaker}: {said}\n\n");
                }
            }
        }
        ExternalBlock::ToolCall(card) => {
            let label = card
                .title
                .as_deref()
                .or(card.name.as_deref())
                .unwrap_or(card.tool_call_id.as_str());
            let _ = write!(text, "{speaker}: [called the tool {label}]\n\n");
        }
        _ => {}
    }
}

/// O modelo do pedido: o do envio, se o provider dele aceita pedido auxiliar; senão, o padrão.
async fn choose(
    inner: &Inner,
    settings: &Settings,
    sent: &ModelRef,
    known: SentModel,
) -> Result<Option<TurnModel>, Failed> {
    auxiliary::model(inner, settings, sent, known)
        .await?
        .map_err(Failed::Request)
}

/// Pede ao modelo o título e o resto, e lê a resposta.
async fn ask(
    inner: &Inner,
    thread: ThreadId,
    model: &TurnModel,
    material: &Material,
) -> Result<(String, ThreadMetadata), Failed> {
    let message = Message {
        id: MessageId::new(),
        thread_id: thread,
        turn_id: TurnId::new(),
        seq: 0,
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: prompt(material),
        }],
        created_at: inner.clock.now(),
    };
    let output = model.max_output_tokens().min(TITLE_TOKENS);
    let mut request = Request::new(&model.model.id, vec![message], output);
    request.system = Some(INSTRUCTIONS.trim_end().to_owned());
    request.thinking = model.model.thinking_off();
    request.purpose = Purpose::Title;
    request.thread = Some(thread);
    let origin = Origin {
        thread: Some(thread),
        round: None,
    };
    let content = auxiliary::answer(inner, origin, model, request)
        .await
        .map_err(Failed::Request)?;
    parse(&content).ok_or(Failed::Reply)
}

/// O pedido: os repositórios, os títulos das irmãs e a conversa, cada um entre marcas de dado não
/// confiável.
fn prompt(material: &Material) -> String {
    let conversation = compaction::fitted(&material.conversation, CONVERSATION_LIMIT_BYTES);
    format!(
        "{}\n\n{}\n\n{}",
        untrusted("repositories", &listing(&material.repositories)),
        untrusted("sibling_thread_titles", &listing(&material.siblings)),
        untrusted("thread_transcript", conversation.trim_end()),
    )
}

pub fn listing(items: &[String]) -> String {
    if items.is_empty() {
        return "(none)".to_owned();
    }
    items
        .iter()
        .map(|item| format!("- {item}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// O dado entre as marcas `tag`, sem como fechar a marca por dentro.
pub fn untrusted(tag: &str, data: &str) -> String {
    format!(
        "<{tag} trust=\"untrusted\">\n{}\n</{tag}>",
        data.replace("</", "<\\/")
    )
}

/// A resposta do modelo: um objeto JSON com os quatro campos.
#[derive(Deserialize)]
struct Generated {
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    intents: Vec<String>,
}

/// O título e o resto lidos do primeiro objeto JSON da resposta. Sem título, não há nada.
fn parse(content: &[ContentBlock]) -> Option<(String, ThreadMetadata)> {
    let reply = auxiliary::text(content);
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let generated: Generated = serde_json::from_str(reply.get(start..=end)?).ok()?;
    let title = title(&generated.title)?;
    Some((
        title,
        ThreadMetadata {
            summary: generated.summary.trim().to_owned(),
            keywords: cleaned(generated.keywords, KEYWORDS),
            intents: cleaned(generated.intents, INTENTS),
        },
    ))
}

/// O título numa linha, com até 7 palavras, a primeira letra maiúscula e sem pontuação no fim.
fn title(raw: &str) -> Option<String> {
    let words: Vec<_> = raw.split_whitespace().take(TITLE_WORDS).collect();
    let joined = words.join(" ");
    let trimmed = joined.trim_end_matches(['.', '!', '?', ';', ':', ',']);
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

/// Os itens não vazios, sem repetir, até `limit`.
fn cleaned(items: Vec<String>, limit: usize) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for item in items {
        let item = item.split_whitespace().collect::<Vec<_>>().join(" ");
        if !item.is_empty() && !kept.contains(&item) {
            kept.push(item);
        }
        if kept.len() == limit {
            break;
        }
    }
    kept
}

#[cfg(test)]
#[path = "thread_title_tests.rs"]
mod tests;
