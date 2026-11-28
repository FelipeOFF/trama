//! The summary of a turn (#171), as the reference's `TurnSummary`: when a turn ends, the auxiliary
//! model, the one of the thread title, sums up in one sentence what the person asked and what the
//! agent did, and the runtime keeps it with the turn for the card of the rail of messages.
//!
//! The request carries the person's messages of the turn and the agent's prose, without tools,
//! thinking or outputs. A turn without both asks nothing. The thread of an external agent asks
//! nothing either, as for its title. A failure stays in the log: the turn does not depend on it.
//! The setting `turn_summary.enabled` turns the summary off, and `turn_summary.model` chooses its
//! model.

use std::fmt::Write as _;
use std::path::PathBuf;

use trama_core::{ContentBlock, Message, MessageId, ModelRef, Purpose, Role, ThreadId, TurnId};
use trama_db::{Db, DbError};
use trama_llm::Request;

use crate::auxiliary::{self, Origin};
use crate::compaction;
use crate::instance_events::InstanceEvent;
use crate::model::{ModelSpec, TurnModel};
use crate::runtime::Inner;
use crate::thread_title::SentModel;
use crate::{Runtime, RuntimeError, Settings};

/// The setting that turns the summary of each turn on and off.
pub const ENABLED_SETTING: &str = "turn_summary.enabled";
/// The setting with the model of the summary, `provider/model-id`; without it, the model of the
/// thread title.
pub const MODEL_SETTING: &str = "turn_summary.model";

/// The output limit of the request: one sentence fits with room.
const SUMMARY_TOKENS: u32 = 512;

/// How much of the request and of the reply goes in the request, in bytes of text.
const PART_LIMIT_BYTES: usize = 16 * 1024;

const INSTRUCTIONS: &str = include_str!("turn_summary/instructions.md");

impl Runtime {
    /// Asks, beside the turns that follow, for the summary of the turn that just ended.
    pub(crate) fn summarize_turn(&self, thread: ThreadId, turn: TurnId) {
        let inner = std::sync::Arc::clone(&self.inner);
        self.summaries
            .spawn(self.inner.redactions(), thread, async move {
                if let Err(error) = summarize(&inner, thread, turn).await {
                    tracing::warn!(%thread, %turn, %error, "failed to summarize the turn");
                }
            });
    }

    /// Waits for the turn summaries under way, the ones that start during the wait included.
    pub async fn wait_turn_summaries(&self) {
        self.summaries.wait(None).await;
    }

    /// Bookmarks the person's message of the thread, or removes its bookmark (#171); a message of
    /// another thread is refused as not found. Every reader of the instance hears the change as
    /// [`InstanceEvent::ThreadChanged`].
    pub async fn set_message_bookmarked(
        &self,
        thread: ThreadId,
        message: MessageId,
        bookmarked: bool,
    ) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.set_message_bookmarked(thread, message, bookmarked))
            .await?;
        self.inner
            .events
            .send(InstanceEvent::ThreadChanged { thread });
        Ok(())
    }
}

/// What the request takes from the turn.
struct Material {
    model: ModelRef,
    workspace_root: Option<PathBuf>,
    request: String,
    response: String,
}

fn gather(db: &Db, thread: ThreadId, turn: TurnId) -> Result<Option<Material>, DbError> {
    let transcript = db.load_transcript(thread)?;
    let Some(record) = transcript
        .turns
        .iter()
        .find(|record| record.turn.id == turn)
    else {
        return Ok(None);
    };
    let mut request = String::new();
    let mut response = String::new();
    for message in &record.messages {
        if crate::checkout_path::is_block(&message.content) {
            continue;
        }
        let text = match message.role {
            Role::User => &mut request,
            Role::Assistant => &mut response,
            Role::System => continue,
        };
        for block in &message.content {
            if let ContentBlock::Text { text: said } = block
                && !said.trim().is_empty()
            {
                let _ = write!(text, "{}\n\n", said.trim());
            }
        }
    }
    Ok(Some(Material {
        model: record.turn.model.clone(),
        workspace_root: db.workspace_root(transcript.thread.workspace_id)?,
        request: request.trim_end().to_owned(),
        response: response.trim_end().to_owned(),
    }))
}

async fn summarize(inner: &Inner, thread: ThreadId, turn: TurnId) -> Result<(), RuntimeError> {
    let Some(material) = inner.db.run(move |db| gather(db, thread, turn)).await? else {
        return Ok(());
    };
    if material.request.is_empty() || material.response.is_empty() {
        return Ok(());
    }
    let settings = inner.live_settings(material.workspace_root.as_deref())?;
    if !settings.get::<bool>(ENABLED_SETTING)?.unwrap_or(true)
        || material.model.provider_id == crate::claude_agent::PROVIDER
        || crate::agents::external(&settings, &material.model.provider_id)?
    {
        return Ok(());
    }
    let Some(model) = choose(inner, thread, &settings, &material.model).await? else {
        tracing::debug!(%thread, "no model accepts the turn summary request");
        return Ok(());
    };
    let Some(summary) = ask(inner, thread, &model, &material).await? else {
        return Ok(());
    };
    let saved = inner
        .db
        .run(move |db| db.save_turn_summary(turn, &summary))
        .await?;
    if saved {
        inner.events.send(InstanceEvent::ThreadChanged { thread });
    }
    Ok(())
}

/// The model of the setting, or else the one of the thread title.
async fn choose(
    inner: &Inner,
    thread: ThreadId,
    settings: &Settings,
    sent: &ModelRef,
) -> Result<Option<TurnModel>, RuntimeError> {
    let chosen = match settings.get::<ModelSpec>(MODEL_SETTING)? {
        Some(spec) => auxiliary::prepared(inner, settings, &spec, None).await?,
        None => auxiliary::model(inner, settings, sent, SentModel::Unprepared).await?,
    };
    chosen.map_err(|reason| RuntimeError::TurnNotSummarized { thread, reason })
}

/// Asks the model for the sentence; a blank reply is none.
async fn ask(
    inner: &Inner,
    thread: ThreadId,
    model: &TurnModel,
    material: &Material,
) -> Result<Option<String>, RuntimeError> {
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
    let output = model.max_output_tokens().min(SUMMARY_TOKENS);
    let mut request = Request::new(&model.model.id, vec![message], output);
    request.system = Some(INSTRUCTIONS.trim_end().to_owned());
    request.thinking = model.model.thinking_off();
    request.purpose = Purpose::TurnSummary;
    request.thread = Some(thread);
    let origin = Origin {
        thread: Some(thread),
        round: None,
    };
    let content = auxiliary::answer(inner, origin, model, request)
        .await
        .map_err(|reason| RuntimeError::TurnNotSummarized { thread, reason })?;
    Ok(sentence(&auxiliary::text(&content)))
}

/// The request, as the reference's: what the person asked and what the agent answered, each
/// between its tags, with no way to close a tag from inside.
fn prompt(material: &Material) -> String {
    let part = |tag: &str, text: &str| {
        let text = compaction::fitted(text, PART_LIMIT_BYTES);
        format!("<{tag}>\n{}\n</{tag}>", text.replace("</", "<\\/"))
    };
    format!(
        "{}\n{}",
        part("user_request", &material.request),
        part("agent_response", &material.response)
    )
}

/// The reply in one line, without the quotes a model may put around it.
fn sentence(reply: &str) -> Option<String> {
    let line = reply.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = line
        .trim_matches(['"', '\u{201c}', '\u{201d}', '\''])
        .trim();
    (!line.is_empty()).then(|| line.to_owned())
}

#[cfg(test)]
#[path = "turn_summary_tests.rs"]
mod tests;
