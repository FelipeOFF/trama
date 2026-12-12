//! The Ask mode of the command palette (#178), as the reference's: the person asks how to do
//! something in Trama, and the auxiliary model, the one of the thread title, answers in a few
//! sentences and names up to three of the app's commands that do it.
//!
//! The request carries the commands the app lists, with their ids and key bindings, and a short
//! introduction to Trama. The model is the one chosen in the open thread's composer, as the
//! reference's `ThreadView::selected_model` (L88), or else the one of the thread's last turn, and
//! the usage counts on the thread; without a thread, or with an external agent's model, the
//! default auxiliary model answers.

use trama_core::{ContentBlock, Message, MessageId, ModelRef, Purpose, Role, ThreadId, TurnId};
use trama_db::ThreadModelContext;
use trama_llm::Request;

use crate::auxiliary::{self, Origin};
use crate::model::{ModelSpec, TurnModel};
use crate::runtime::{Inner, refresh_redaction_for};
use crate::thread_title::SentModel;
use crate::{Runtime, RuntimeError};

/// The output limit of the request: three sentences and the line of commands fit with room.
const ANSWER_TOKENS: u32 = 1024;

/// How many commands the answer names, at most.
const MAX_COMMANDS: usize = 3;

/// What the person reads when no provider can answer, as the reference.
pub const NO_MODEL: &str =
    "No model is available. Go to the settings to configure an LLM provider.";

const INSTRUCTIONS: &str = include_str!("palette_ask/instructions.md");
const TRAMA_101: &str = include_str!("palette_ask/trama_101.md");

/// A command of the app the answer may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteCommand {
    /// The command's id, as `trama_app::NewThread`.
    pub id: String,
    /// What the palette calls it, as "New Thread".
    pub label: String,
    /// Its key binding, as "⌘N", if it has one.
    pub keybinding: Option<String>,
}

/// The model's answer: the sentences, and the ids of the commands it named that the app has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteAnswer {
    pub text: String,
    pub commands: Vec<String>,
}

impl Runtime {
    /// Asks the auxiliary model how to do what the question says in Trama, with the app's
    /// commands; the usage is recorded with the purpose `palette_ask`, on the thread if one is
    /// open. `model` is the one chosen in the open thread's composer, if any.
    pub async fn ask_palette(
        &self,
        thread: Option<ThreadId>,
        model: Option<&ModelSpec>,
        question: &str,
        commands: &[PaletteCommand],
    ) -> Result<PaletteAnswer, RuntimeError> {
        let context = match thread {
            Some(thread) => Some(
                self.inner
                    .db
                    .run(move |db| db.thread_model_context(thread))
                    .await?,
            ),
            None => None,
        };
        let checkout = context.as_ref().map(|context| context.checkout);
        let redactions = refresh_redaction_for(&self.inner, checkout).await?;
        let refused = |reason: String| RuntimeError::PaletteNotAnswered {
            reason: redactions.text(&reason).into_owned(),
        };
        let chosen = model.map(|spec| ModelRef {
            provider_id: spec.provider.clone(),
            model_id: spec.model.clone(),
            effort: spec.effort,
        });
        let model = choose(&self.inner, context, chosen)
            .await?
            .map_err(refused)?
            .ok_or_else(|| refused(NO_MODEL.to_owned()))?;
        let message = Message {
            id: MessageId::new(),
            thread_id: thread.unwrap_or_default(),
            turn_id: TurnId::new(),
            seq: 0,
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: redactions.text(question.trim()).into_owned(),
            }],
            created_at: self.inner.clock.now(),
        };
        let output = model.max_output_tokens().min(ANSWER_TOKENS);
        let mut request = Request::new(&model.model.id, vec![message], output);
        request.system = Some(instructions(commands));
        request.thinking = model.model.thinking_off();
        request.purpose = Purpose::PaletteAsk;
        request.thread = thread;
        let origin = Origin {
            thread,
            round: None,
        };
        let content = auxiliary::answer(&self.inner, origin, &model, request)
            .await
            .map_err(refused)?;
        let mut answer = parse(&auxiliary::text(&content), commands);
        answer.text = redactions.text(&answer.text).into_owned();
        Ok(answer)
    }
}

/// The model chosen in the open thread's composer, or else the one of its last turn, or else the
/// default auxiliary model.
async fn choose(
    inner: &Inner,
    context: Option<ThreadModelContext>,
    chosen: Option<ModelRef>,
) -> Result<Result<Option<TurnModel>, String>, RuntimeError> {
    let root = context
        .as_ref()
        .and_then(|context| context.workspace_root.as_deref());
    let settings = inner.live_settings(root)?;
    let thread_model = context.and_then(|context| chosen.or(context.latest_model));
    if let Some(sent) = thread_model
        && !auxiliary::is_external_agent(&settings, &sent.provider_id)?
    {
        return auxiliary::model(inner, &settings, &sent, SentModel::Unprepared).await;
    }
    match auxiliary::default(inner, &settings).await? {
        Some(chosen) => auxiliary::prepared(inner, &settings, &chosen.spec, chosen.listed).await,
        None => Ok(Ok(None)),
    }
}

/// The system prompt: the reference's, with the commands and the introduction in place.
fn instructions(commands: &[PaletteCommand]) -> String {
    let manifest: String = commands
        .iter()
        .map(|command| match &command.keybinding {
            Some(keys) => format!("- {}: {}, keybinding: {keys}\n", command.id, command.label),
            None => format!("- {}: {}\n", command.id, command.label),
        })
        .collect();
    INSTRUCTIONS
        .replace("{COMMAND_MANIFEST}\n", &manifest)
        .replace("{TRAMA_101}", TRAMA_101.trim_end())
        .trim_end()
        .to_owned()
}

/// The sentences before the last `COMMANDS:` line, and the ids it names that the app has.
fn parse(reply: &str, commands: &[PaletteCommand]) -> PaletteAnswer {
    let reply = reply.trim();
    let (text, named) = match reply.rfind("COMMANDS:") {
        Some(at) => (&reply[..at], &reply[at + "COMMANDS:".len()..]),
        None => (reply, ""),
    };
    let mut ids: Vec<String> = Vec::new();
    for id in named.split(',').map(|id| id.trim().trim_matches('`')) {
        if ids.len() < MAX_COMMANDS
            && commands.iter().any(|command| command.id == id)
            && !ids.iter().any(|kept| kept == id)
        {
            ids.push(id.to_owned());
        }
    }
    PaletteAnswer {
        text: text.trim().to_owned(),
        commands: ids,
    }
}

#[cfg(test)]
#[path = "palette_ask_tests.rs"]
mod tests;
