//! A tool `merge_checkout` (K11): o agente de uma thread isolada leva a cópia de volta à pasta
//! original. Ela segue as permissões: pede confirmação à pessoa por padrão e roda sozinha quando
//! `permissions.allow` a lista, que é como um loop do agente mescla sem a pessoa.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use trama_core::ThreadId;
use trama_db::Isolation;
use trama_llm::ToolDefinition;

use super::{allowed, merge};
use crate::TurnEvent;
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
}

/// Uma tool que pede a confirmação da pessoa antes de rodar, à espera da resposta de quem lê o
/// turno. Sem resposta, a tool não roda quando o último clone do pedido sai de cena.
#[derive(Debug, Clone)]
pub struct ConfirmationPrompt {
    tool: String,
    question: String,
    reply: Arc<Waiting>,
}

#[derive(Debug)]
struct Waiting(Mutex<Option<oneshot::Sender<bool>>>);

impl Waiting {
    fn take(&self) -> Option<oneshot::Sender<bool>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(sender) = self.take() {
            let _ = sender.send(false);
        }
    }
}

impl ConfirmationPrompt {
    /// Um pedido da tool `tool`, e onde chega a resposta: `false` quando o último clone sai de cena
    /// sem resposta.
    pub fn new(tool: &str, question: String) -> (Self, oneshot::Receiver<bool>) {
        let (sender, receiver) = oneshot::channel();
        let prompt = Self {
            tool: tool.to_owned(),
            question,
            reply: Arc::new(Waiting(Mutex::new(Some(sender)))),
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

    /// Se o pedido ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.reply
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|sender| !sender.is_closed())
    }

    /// Responde: `true` deixa a tool rodar. Devolve se o pedido ainda esperava a resposta.
    pub fn answer(&self, allow: bool) -> bool {
        self.reply
            .take()
            .is_some_and(|sender| sender.send(allow).is_ok())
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
                          for review. The person confirms the merge unless the settings allow it."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        }
    }

    fn summary(&self, _input: &Value) -> String {
        "isolated checkout".to_owned()
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, _input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move {
            let Some(access) = context.isolation.clone() else {
                return ToolOutput::error(
                    "merge_checkout runs only in a turn of an isolated thread.",
                );
            };
            let thread = access.thread;
            let origin = access
                .inner
                .db
                .run(move |db| {
                    let isolation = db.isolation(thread)?.filter(Isolation::is_live);
                    isolation
                        .map(|isolation| {
                            db.checkout(isolation.origin).map(|checkout| checkout.root)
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
                let question = format!(
                    "o agente quer mesclar o checkout isolado da thread em {}",
                    origin.display()
                );
                let (prompt, answer) = ConfirmationPrompt::new(NAME, question);
                let _ = access.events.send(TurnEvent::Confirmation(prompt));
                if !answer.await.unwrap_or(false) {
                    return ToolOutput::error(
                        "The person did not allow the merge, so nothing was merged. Ask them \
                         before trying again, or let them run `trama thread merge`.",
                    );
                }
            }
            match merge::merge(&access.inner, access.thread).await {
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

#[cfg(test)]
mod tests {
    use super::ConfirmationPrompt;

    #[tokio::test]
    async fn a_confirmation_answers_once_and_a_dropped_one_refuses() {
        let (prompt, answer) = ConfirmationPrompt::new("merge_checkout", "mesclar?".to_owned());
        let copy = prompt.clone();
        assert_eq!(prompt, copy);
        assert!(prompt.is_pending());
        assert!(copy.answer(true));
        assert!(!prompt.is_pending());
        assert!(!prompt.answer(false));
        assert!(answer.await.unwrap());

        let (prompt, answer) = ConfirmationPrompt::new("merge_checkout", "mesclar?".to_owned());
        drop(prompt);
        assert!(!answer.await.unwrap());
    }
}
