//! The tags of the instance (#145, L27): the person creates, renames, recolors and deletes them,
//! and applies them to threads, to the threads below one ("Apply Tag to Subthreads"), or asks the
//! model to choose one ("Auto-tag Thread", L57).
//!
//! "Auto-tag Thread" works as the reference's: each click asks the auxiliary model for one tag,
//! with `<existing_tags>`, `<thread_title>` and `<transcript>`, and the reply is
//! `{"name":"..."}`. A tag whose name matches (trimmed, in any case) is reused; otherwise a new
//! tag is created with the color fewest tags have.
//!
//! Every change goes through the instance event channel: [`InstanceEvent::TagsChanged`] for a tag,
//! [`InstanceEvent::ThreadChanged`] for each thread whose tags changed.

use std::path::PathBuf;

use serde::Deserialize;
use trama_core::{
    ContentBlock, Message, MessageId, ModelRef, Purpose, Role, Tag, TagColor, TagId, ThreadId,
    TurnId,
};
use trama_db::{Db, DbError, ThreadTags};
use trama_llm::Request;

use crate::auxiliary::{self, Origin};
use crate::compaction;
use crate::instance_events::{InstanceEvent, InstanceEvents};
use crate::runtime::Inner;
use crate::thread_title::{self, SentModel};
use crate::{Runtime, RuntimeError};

/// The output limit of the request: one short name.
const TAG_TOKENS: u32 = 1_024;

/// How much of the conversation the request carries, in bytes of text.
const CONVERSATION_LIMIT_BYTES: usize = 32 * 1024;

const INSTRUCTIONS: &str = include_str!("thread_tags/instructions.md");

impl Runtime {
    /// The tags of the instance, the oldest first, and the tags of each thread.
    pub async fn thread_tags(&self) -> Result<ThreadTags, RuntimeError> {
        self.inner.db.run(|db| db.thread_tags()).await
    }

    /// Creates a tag with the name, trimmed, and the color. A blank name, or one that another tag
    /// has in any case, is refused with [`trama_db::TagNameRefusal`].
    pub async fn create_tag(
        &self,
        name: impl Into<String>,
        color: TagColor,
    ) -> Result<Tag, RuntimeError> {
        let name = name.into();
        self.tag_changed(move |db| db.create_tag(&name, color))
            .await
    }

    /// Updates the name and color, with the refusals of [`Runtime::create_tag`].
    pub async fn update_tag(
        &self,
        tag: TagId,
        name: impl Into<String>,
        color: TagColor,
    ) -> Result<Tag, RuntimeError> {
        let name = name.into();
        self.tag_changed(move |db| db.update_tag(tag, &name, color))
            .await
    }

    /// Deletes the tag and takes it off every thread; the threads stay.
    pub async fn delete_tag(&self, tag: TagId) -> Result<(), RuntimeError> {
        self.change_tags(move |db, events| {
            let threads = db.delete_tag(tag)?;
            events.send(InstanceEvent::TagsChanged);
            threads_changed(events, threads);
            Ok(())
        })
        .await
    }

    /// Toggles the tag of the color shortcut on the thread (#160), as the reference: the tag the
    /// shortcut already applies, else the tag named after the color when it has the color, else
    /// a new one named after the color ("Orange", or "Orange 2" when the name is taken). Choosing
    /// or making the tag is a change of the tags, which every reader hears.
    pub async fn toggle_color_tag(
        &self,
        thread: ThreadId,
        color: TagColor,
    ) -> Result<(), RuntimeError> {
        self.change_tags(move |db, events| {
            if db.toggle_color_tag(thread, color)? {
                events.send(InstanceEvent::TagsChanged);
            }
            threads_changed(events, [thread]);
            Ok(())
        })
        .await
    }

    /// Toggles an existing tag on the thread, ignoring a tag that was deleted.
    pub async fn toggle_thread_tag(
        &self,
        thread: ThreadId,
        tag: TagId,
    ) -> Result<(), RuntimeError> {
        self.change_tags(move |db, events| {
            if db.toggle_thread_tag(thread, tag)? {
                threads_changed(events, [thread]);
            }
            Ok(())
        })
        .await
    }

    /// Applies the tag to the thread, or takes it off.
    pub async fn set_thread_tag(
        &self,
        thread: ThreadId,
        tag: TagId,
        applied: bool,
    ) -> Result<(), RuntimeError> {
        self.change_tags(move |db, events| {
            if db.set_thread_tag(thread, tag, applied)? {
                threads_changed(events, [thread]);
            }
            Ok(())
        })
        .await
    }

    /// Applies every tag of the thread to all the threads below it, at any depth ("Apply Tag to
    /// Subthreads"), and returns the threads that changed.
    pub async fn apply_tags_to_subthreads(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<ThreadId>, RuntimeError> {
        self.change_tags(move |db, events| {
            let changed = db.apply_tags_to_subthreads(thread)?;
            threads_changed(events, changed.iter().copied());
            Ok(changed)
        })
        .await
    }

    /// Asks the model for the one tag that fits the thread best ("Auto-tag Thread", L57), with
    /// the model of its last turn or, when its provider takes no side request, the default one,
    /// and applies it: the tag whose name matches, or a new one with the least used color. A
    /// thread with no conversation or a reply without the expected JSON is refused with
    /// [`RuntimeError::TagsNotApplied`].
    pub async fn auto_tag_thread(&self, thread: ThreadId) -> Result<Tag, RuntimeError> {
        let (name, offered) = auto_tag(&self.inner, thread).await?;
        let refused = RuntimeError::TagsNotApplied {
            thread,
            reason: "the reply has no tag name".to_owned(),
        };
        let applied = self
            .change_tags(move |db, events| {
                let (applied, added, created) =
                    db.apply_suggested_tags(thread, &[name], &offered)?;
                if created {
                    events.send(InstanceEvent::TagsChanged);
                }
                if added {
                    threads_changed(events, [thread]);
                }
                Ok(applied)
            })
            .await?;
        applied.into_iter().next().ok_or(refused)
    }

    async fn tag_changed<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Db) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        self.change_tags(move |db, events| {
            let value = change(db)?;
            events.send(InstanceEvent::TagsChanged);
            Ok(value)
        })
        .await
    }

    // Emit from the database job, after commit, even when the caller dropped the future.
    async fn change_tags<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Db, &InstanceEvents) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        let events = self.inner.events.clone();
        self.inner.db.run(move |db| change(db, &events)).await
    }
}

fn threads_changed(events: &InstanceEvents, threads: impl IntoIterator<Item = ThreadId>) {
    for thread in threads {
        events.send(InstanceEvent::ThreadChanged { thread });
    }
}

/// What the request carries of the thread.
struct Material {
    tags: Vec<Tag>,
    last_model: Option<ModelRef>,
    workspace_root: Option<PathBuf>,
    title: Option<String>,
    conversation: String,
}

fn gather(db: &Db, thread: ThreadId) -> Result<Material, DbError> {
    let tags = db.tags()?;
    let (transcript, queue) = db.load_transcript_with_queue(thread)?;
    let last_model = transcript
        .turns
        .last()
        .map(|record| record.turn.model.clone());
    let conversation = thread_title::conversation(&transcript, &queue);
    Ok(Material {
        tags,
        last_model,
        workspace_root: db.workspace_root(transcript.thread.workspace_id)?,
        title: transcript.thread.title,
        conversation,
    })
}

async fn auto_tag(inner: &Inner, thread: ThreadId) -> Result<(String, Vec<Tag>), RuntimeError> {
    let refused = |reason: &str| RuntimeError::TagsNotApplied {
        thread,
        reason: reason.to_owned(),
    };
    let material = inner.db.run(move |db| gather(db, thread)).await?;
    let Some(sent) = &material.last_model else {
        return Err(refused("the thread has no conversation yet"));
    };
    let settings = inner.live_settings(material.workspace_root.as_deref())?;
    let model = auxiliary::model(inner, &settings, sent, SentModel::Unprepared)
        .await?
        .map_err(|error| refused(&error))?
        .ok_or_else(|| refused("no model is available"))?;
    let message = Message {
        id: MessageId::new(),
        thread_id: thread,
        turn_id: TurnId::new(),
        seq: 0,
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: prompt(&material),
        }],
        created_at: inner.clock.now(),
    };
    let output = model.max_output_tokens().min(TAG_TOKENS);
    let mut request = Request::new(&model.model.id, vec![message], output);
    request.system = Some(INSTRUCTIONS.trim_end().to_owned());
    request.thinking = model.model.thinking_off();
    request.purpose = Purpose::AutoTag;
    request.thread = Some(thread);
    let origin = Origin {
        thread: Some(thread),
        round: None,
    };
    let content = auxiliary::answer(inner, origin, &model, request)
        .await
        .map_err(|error| refused(&error))?;
    let name = parse(&content).ok_or_else(|| refused("the reply has no tag name"))?;
    Ok((name, material.tags))
}

/// The request, as the reference's: the existing tags, the title and the transcript, each between
/// marks of untrusted data.
fn prompt(material: &Material) -> String {
    let names: Vec<String> = material.tags.iter().map(|tag| tag.name.clone()).collect();
    let conversation = compaction::fitted(&material.conversation, CONVERSATION_LIMIT_BYTES);
    format!(
        "{}\n\n{}\n\n{}",
        thread_title::untrusted("existing_tags", &thread_title::listing(&names)),
        thread_title::untrusted(
            "thread_title",
            material.title.as_deref().unwrap_or("(none)")
        ),
        thread_title::untrusted("transcript", conversation.trim_end()),
    )
}

#[derive(Deserialize)]
struct Chosen {
    name: String,
}

/// The name in the first JSON object of the reply, `{"name":"..."}`, if it is not blank.
fn parse(content: &[ContentBlock]) -> Option<String> {
    let reply = auxiliary::text(content);
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let chosen: Chosen = serde_json::from_str(reply.get(start..=end)?).ok()?;
    let name = chosen.name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
#[path = "thread_tags_tests.rs"]
mod tests;
