//! The Ask mode of the command palette (#178), as the reference's: the person asks how to do
//! something in Trama, and the auxiliary model, the one of the thread title, answers in a few
//! sentences and names up to three of the app's commands that do it.
//!
//! The request carries the commands the app lists, with their ids and key bindings, and a short
//! introduction to Trama. With an open thread, the model is the one of its title and the usage
//! counts on the thread; without one, the default auxiliary model answers.

use trama_core::{ContentBlock, Message, MessageId, Purpose, Role, ThreadId, TurnId};
use trama_llm::Request;

use crate::auxiliary::{self, Origin};
use crate::model::TurnModel;
use crate::runtime::Inner;
use crate::thread_title::SentModel;
use crate::{Runtime, RuntimeError};

/// The output limit of the request: three sentences and the line of commands fit with room.
const ANSWER_TOKENS: u32 = 1024;

/// How many commands the answer names, at most.
const MAX_COMMANDS: usize = 3;

/// What the person reads when no provider can answer, as the reference.
const NO_MODEL: &str = "No model is available. Go to the settings to configure an LLM provider.";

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
    /// open.
    pub async fn ask_palette(
        &self,
        thread: Option<ThreadId>,
        question: &str,
        commands: &[PaletteCommand],
    ) -> Result<PaletteAnswer, RuntimeError> {
        let refused = |reason: String| RuntimeError::PaletteNotAnswered { reason };
        let model = choose(&self.inner, thread)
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
                text: question.trim().to_owned(),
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
        Ok(parse(&auxiliary::text(&content), commands))
    }
}

/// The model of the open thread's title, or else the default auxiliary model.
async fn choose(
    inner: &Inner,
    thread: Option<ThreadId>,
) -> Result<Result<Option<TurnModel>, String>, RuntimeError> {
    let place = match thread {
        Some(thread) => {
            inner
                .db
                .run(move |db| {
                    let transcript = db.load_transcript(thread)?;
                    let root = db.workspace_root(transcript.thread.workspace_id)?;
                    let sent = transcript
                        .turns
                        .last()
                        .map(|record| record.turn.model.clone());
                    Ok((root, sent))
                })
                .await?
        }
        None => (None, None),
    };
    let (root, sent) = place;
    let settings = inner.live_settings(root.as_deref())?;
    if let Some(sent) = sent
        && sent.provider_id != crate::claude_agent::PROVIDER
        && !crate::agents::external(&settings, &sent.provider_id)?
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
