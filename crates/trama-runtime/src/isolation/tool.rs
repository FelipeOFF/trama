//! A tool `merge_checkout` (K11): o agente de uma thread isolada leva a cópia de volta à pasta
//! original. With `thread`, the agent of a parent brings back the copy of a native subagent it
//! started (#184, L102, L103). Ela segue as permissões: pede confirmação à pessoa por padrão e roda sozinha quando
//! `permissions.allow` a lista, que é como um loop do agente mescla sem a pessoa.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use trama_core::ThreadId;
use trama_db::Isolation;
use trama_llm::ToolDefinition;

use super::{allowed, merge};
use crate::TurnEvent;
use crate::ipc::{Answer, Remote, Waiting};
use crate::runtime::Inner;
use crate::tools::{Tool, ToolContext, ToolFuture, ToolOutput};

/// O nome da tool.
pub const NAME: &str = "merge_checkout";

/// O que a tool `merge_checkout` enxerga do turno: o runtime, a thread, quem acompanha o turno e
/// as settings dela.
#[derive(Debug, Clone)]
pub struct IsolationAccess {
    pub(crate) inner: Arc<Inner>,
    pub(crate) thread: ThreadId,
    pub(crate) events: mpsc::UnboundedSender<TurnEvent>,
    pub(crate) settings_root: Option<PathBuf>,
    /// The runtime that runs the turn, where `spawn_subthread` starts a child (#184).
    pub(crate) runtime: Option<crate::runtime::WeakRuntime>,
}

/// Uma tool que pede a confirmação da pessoa antes de rodar, à espera da resposta de quem lê o
/// turno. Sem resposta, a tool não roda quando o último clone do pedido sai de cena.
#[derive(Debug, Clone)]
pub struct ConfirmationPrompt {
    tool: String,
    question: String,
    english_question: Option<String>,
    /// The answer the request still waits for: `false` when the last clone leaves without one.
    reply: Arc<Waiting<bool>>,
}

impl ConfirmationPrompt {
    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.reply).addr()
    }

    /// Um pedido da tool `tool`, e onde chega a resposta: `false` quando o último clone sai de cena
    /// sem resposta.
    pub fn new(tool: &str, question: String) -> (Self, oneshot::Receiver<bool>) {
        let (sender, receiver) = oneshot::channel();
        let prompt = Self {
            tool: tool.to_owned(),
            question,
            english_question: None,
            reply: Arc::new(Waiting::here(sender, || false)),
        };
        (prompt, receiver)
    }

    /// A tool que pede.
    pub fn tool(&self) -> &str {
        &self.tool
    }

    /// O que a tool vai fazer, para a pessoa ler.
    pub fn question(&self) -> &str {
        &self.question
    }

    /// The question for the desktop transcript, whose interface is in English (L29).
    pub fn question_in_english(&self) -> &str {
        self.english_question.as_deref().unwrap_or(&self.question)
    }

    /// The request of the app's turn, as a client of its socket rebuilds it (#139): the answer
    /// goes to the app.
    pub(crate) fn remote(
        tool: String,
        question: String,
        english_question: String,
        remote: Remote,
    ) -> Self {
        Self {
            tool,
            question,
            english_question: Some(english_question),
            reply: Arc::new(Waiting::app(
                remote,
                |allow| Answer::Confirmation { allow },
                || false,
            )),
        }
    }

    /// Se o pedido ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.reply.is_pending()
    }

    /// Responde: `true` deixa a tool rodar. Devolve se o pedido ainda esperava a resposta.
    pub fn answer(&self, allow: bool) -> bool {
        self.reply.send(allow)
    }

    /// What fires when the request gets its answer, from any clone, or no clone is left.
    pub(crate) fn answered(&self) -> trama_llm::CancellationToken {
        self.reply.settled()
    }

    /// A handle that does not keep the request open (#138).
    pub(crate) fn downgrade(&self) -> WeakConfirmation {
        WeakConfirmation {
            tool: self.tool.clone(),
            question: self.question.clone(),
            english_question: self.english_question.clone(),
            reply: Arc::downgrade(&self.reply),
        }
    }
}

/// A confirmation that the handle does not keep open: it answers while some prompt of the
/// request lives (#138).
#[derive(Debug, Clone)]
pub struct WeakConfirmation {
    tool: String,
    question: String,
    english_question: Option<String>,
    reply: std::sync::Weak<Waiting<bool>>,
}

impl WeakConfirmation {
    pub(crate) fn upgrade(&self) -> Option<ConfirmationPrompt> {
        Some(ConfirmationPrompt {
            tool: self.tool.clone(),
            question: self.question.clone(),
            english_question: self.english_question.clone(),
            reply: self.reply.upgrade()?,
        })
    }
}

impl PartialEq for ConfirmationPrompt {
    fn eq(&self, other: &Self) -> bool {
        (&self.tool, &self.question) == (&other.tool, &other.question)
    }
}

impl Eq for ConfirmationPrompt {}

/// As tools do turno com a `merge_checkout`, em toda thread: a lista de tools faz parte do
/// prefixo do cache, e isolar ou recolher a cópia não a muda (ADR 0007). Numa thread que não
/// está isolada, a tool recusa.
pub fn offered(tools: Arc<crate::tools::ToolSet>) -> Arc<crate::tools::ToolSet> {
    Arc::new(tools.plus(vec![Arc::new(MergeCheckout)]))
}

/// A tool `merge_checkout`.
pub struct MergeCheckout;

impl Tool for MergeCheckout {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_owned(),
            description: "Merge this thread's isolated checkout back into the original folder; in \
                          a thread that does not work in an isolated checkout, it only refuses. In \
                          a git worktree, commit your work on the thread's branch first: the merge \
                          runs `git merge --no-ff` into the original's current branch, and a \
                          conflict stays as git leaves it. In a copy without git, the edits are \
                          joined with the original's and the files both sides changed are listed \
                          for review. The person confirms the merge unless the settings allow it. \
                          With `thread`, it merges instead the isolated checkout of a subthread \
                          this thread started with `spawn_subthread`: that is how the \
                          subthread's changes come back here."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "thread": {
                        "type": "string",
                        "description": "The thread ID or `trama://thread/` link of a subthread \
                                        this thread started, whose isolated checkout to merge. \
                                        Omit it to merge this thread's own."
                    }
                },
                "additionalProperties": false
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["thread"].as_str().map_or_else(
            || "isolated checkout".to_owned(),
            |thread| format!("subthread {thread}"),
        )
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move {
            let Some(access) = context.isolation.clone() else {
                return ToolOutput::error(
                    "merge_checkout runs only in a turn of an isolated thread.",
                );
            };
            let thread = match merged_thread(&access, &input).await {
                Ok(thread) => thread,
                Err(refusal) => return ToolOutput::error(refusal),
            };
            let parent = (thread != access.thread).then_some(access.thread);
            let origin = access
                .inner
                .db
                .run(move |db| {
                    let isolation = db.isolation(thread)?.filter(Isolation::is_live);
                    isolation
                        .map(|isolation| match parent {
                            Some(parent) => merge::parent_root(db, parent),
                            None => db.checkout(isolation.origin).map(|checkout| checkout.root),
                        })
                        .transpose()
                })
                .await
                .ok()
                .flatten();
            let Some(origin) = origin else {
                return ToolOutput::error(
                    "This thread does not work in an isolated checkout, so there is nothing to \
                     merge: its edits already land in the original folder.",
                );
            };
            let allowed = access
                .inner
                .live_settings(access.settings_root.as_deref())
                .ok()
                .and_then(|settings| allowed(&settings).ok())
                .unwrap_or_default();
            if !allowed.iter().any(|name| name == NAME) {
                let whose = if thread == access.thread {
                    "this thread's isolated checkout".to_owned()
                } else {
                    format!("the isolated checkout of the subthread {thread}")
                };
                let question = format!(
                    "The agent wants to merge {whose} into {}.",
                    origin.display()
                );
                let (prompt, answer) = ConfirmationPrompt::new(NAME, question);
                let _settle_on_drop = prompt.answered().drop_guard();
                let _ = access.events.send(TurnEvent::Confirmation(prompt));
                if !answer.await.unwrap_or(false) {
                    return ToolOutput::error(
                        "The person did not allow the merge, so nothing was merged. Ask them \
                         before trying again, or let them run `trama thread merge`.",
                    );
                }
            }
            match merge::merge_into(&access.inner, thread, parent.map(|parent| (parent, origin)))
                .await
            {
                Ok(report) => {
                    let text = format!("Merge of the isolated checkout:\n{}", report.for_agent());
                    if report.incomplete() {
                        ToolOutput::error(text)
                    } else {
                        ToolOutput::ok(text)
                    }
                }
                Err(error) => ToolOutput::error(format!("The merge did not run: {error}")),
            }
        })
    }
}

/// The thread whose copy the call merges: the turn's own, or the subthread it names, which must
/// be a native subagent the turn's thread started.
async fn merged_thread(access: &IsolationAccess, input: &Value) -> Result<ThreadId, String> {
    let Some(named) = input.get("thread").filter(|value| !value.is_null()) else {
        return Ok(access.thread);
    };
    let named = named
        .as_str()
        .ok_or_else(|| "`thread` must be a thread ID or link.".to_owned())?;
    let id = named.trim();
    let id = id
        .strip_prefix(crate::mention_links::THREAD_LINK)
        .unwrap_or(id);
    let child: ThreadId = id
        .parse()
        .map_err(|_| format!("`{named}` is not a thread ID or `trama://thread/` link."))?;
    let parent = access.thread;
    let link = access
        .inner
        .db
        .run(move |db| db.native_child(child))
        .await
        .map_err(|error| format!("The subthread could not be read: {error}"))?;
    match link {
        Some(link) if link.parent == parent => Ok(child),
        _ => Err(format!(
            "`{child}` is not a subthread this thread started, so its checkout is not merged here."
        )),
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
