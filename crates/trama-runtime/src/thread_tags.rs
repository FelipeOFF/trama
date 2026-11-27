//! The tags of the instance (#145, L27): the person creates, renames, recolors and deletes them,
//! and applies them to threads, to the threads below one ("Apply Tag to Subthreads"), or asks the
//! model to choose them ("Auto-tag Thread").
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
use crate::instance_events::InstanceEvent;
use crate::runtime::Inner;
use crate::thread_title::{self, SentModel};
use crate::{Runtime, RuntimeError};

/// The output limit of the request: a short list of names.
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

    /// Renames the tag, with the refusals of [`Runtime::create_tag`].
    pub async fn rename_tag(
        &self,
        tag: TagId,
        name: impl Into<String>,
    ) -> Result<Tag, RuntimeError> {
        let name = name.into();
        self.tag_changed(move |db| db.rename_tag(tag, &name)).await
    }

    /// Gives the tag another color.
    pub async fn set_tag_color(&self, tag: TagId, color: TagColor) -> Result<Tag, RuntimeError> {
        self.tag_changed(move |db| db.set_tag_color(tag, color))
            .await
    }

    /// Deletes the tag and takes it off every thread; the threads stay.
    pub async fn delete_tag(&self, tag: TagId) -> Result<(), RuntimeError> {
        let threads = self.tag_changed(move |db| db.delete_tag(tag)).await?;
        self.threads_changed(threads);
        Ok(())
    }

    /// The tag of a color shortcut of the thread's menu: the first tag with the color, or a new
    /// one named after it, as the reference.
    pub async fn color_tag(&self, color: TagColor) -> Result<Tag, RuntimeError> {
        self.tag_changed(move |db| db.ensure_color_tag(color)).await
    }

    /// Applies the tag to the thread, or takes it off.
    pub async fn set_thread_tag(
        &self,
        thread: ThreadId,
        tag: TagId,
        applied: bool,
    ) -> Result<(), RuntimeError> {
        let changed = self
            .inner
            .db
            .run(move |db| db.set_thread_tag(thread, tag, applied))
            .await?;
        if changed {
            self.threads_changed([thread]);
        }
        Ok(())
    }

    /// Applies every tag of the thread to all the threads below it, at any depth ("Apply Tag to
    /// Subthreads"), and returns the threads that changed.
    pub async fn apply_tags_to_subthreads(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<ThreadId>, RuntimeError> {
        let changed = self
            .inner
            .db
            .run(move |db| db.apply_tags_to_subthreads(thread))
            .await?;
        self.threads_changed(changed.clone());
        Ok(changed)
    }

    /// Asks the model which of the instance's tags fit the thread ("Auto-tag Thread"), with the
    /// model of its last turn or, when its provider takes no side request, the default one, and
    /// applies them; returns the tags the model chose. A thread with no conversation, an instance
    /// without tags or a reply without the expected JSON is refused with
    /// [`RuntimeError::TagsNotApplied`].
    pub async fn auto_tag_thread(&self, thread: ThreadId) -> Result<Vec<Tag>, RuntimeError> {
        let chosen = auto_tag(&self.inner, thread).await?;
        let ids: Vec<TagId> = chosen.iter().map(|tag| tag.id).collect();
        let added = self
            .inner
            .db
            .run(move |db| db.add_thread_tags(thread, &ids))
            .await?;
        if !added.is_empty() {
            self.threads_changed([thread]);
        }
        Ok(chosen)
    }

    async fn tag_changed<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Db) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        let value = self.inner.db.run(change).await?;
        self.inner.events.send(InstanceEvent::TagsChanged);
        Ok(value)
    }

    fn threads_changed(&self, threads: impl IntoIterator<Item = ThreadId>) {
        for thread in threads {
            self.inner
                .events
                .send(InstanceEvent::ThreadChanged { thread });
        }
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
    let tags = db.thread_tags()?.tags;
    let transcript = db.load_transcript(thread)?;
    let last_model = transcript
        .turns
        .last()
        .map(|record| record.turn.model.clone());
    let conversation = thread_title::conversation(&transcript, &db.queue(thread)?);
    Ok(Material {
        tags,
        last_model,
        workspace_root: db.workspace_root(transcript.thread.workspace_id)?,
        title: transcript.thread.title,
        conversation,
    })
}

async fn auto_tag(inner: &Inner, thread: ThreadId) -> Result<Vec<Tag>, RuntimeError> {
    let refused = |reason: &str| RuntimeError::TagsNotApplied {
        thread,
        reason: reason.to_owned(),
    };
    let material = inner.db.run(move |db| gather(db, thread)).await?;
    if material.tags.is_empty() {
        return Err(refused("there are no tags yet"));
    }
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
    // The tags describe the thread, as its title: their usage counts with the title's.
    request.purpose = Purpose::Title;
    request.thread = Some(thread);
    let origin = Origin {
        thread: Some(thread),
        round: None,
    };
    let content = auxiliary::answer(inner, origin, &model, request)
        .await
        .map_err(|error| refused(&error))?;
    let names = parse(&content).ok_or_else(|| refused("the reply has no tags"))?;
    Ok(chosen(material.tags, &names))
}

/// The request: the tags, the title and the conversation, each between marks of untrusted data.
fn prompt(material: &Material) -> String {
    let names: Vec<String> = material.tags.iter().map(|tag| tag.name.clone()).collect();
    let conversation = compaction::fitted(&material.conversation, CONVERSATION_LIMIT_BYTES);
    format!(
        "{}\n\n{}\n\n{}",
        thread_title::untrusted("tags", &thread_title::listing(&names)),
        thread_title::untrusted(
            "thread_title",
            material.title.as_deref().unwrap_or("(none)")
        ),
        thread_title::untrusted("thread_transcript", conversation.trim_end()),
    )
}

#[derive(Deserialize)]
struct Chosen {
    tags: Vec<String>,
}

/// The names in the first JSON object of the reply.
fn parse(content: &[ContentBlock]) -> Option<Vec<String>> {
    let reply = auxiliary::text(content);
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let chosen: Chosen = serde_json::from_str(reply.get(start..=end)?).ok()?;
    Some(chosen.tags)
}

/// The instance's tags the names give, in any case, in the instance's order; a name of no tag
/// is left out.
fn chosen(tags: Vec<Tag>, names: &[String]) -> Vec<Tag> {
    tags.into_iter()
        .filter(|tag| {
            names
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(&tag.name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str) -> Tag {
        Tag {
            id: TagId::new(),
            name: name.to_owned(),
            color: TagColor::Gray,
        }
    }

    #[test]
    fn the_chosen_tags_are_the_named_ones_in_the_instance_order() {
        let (docs, parser) = (tag("Docs"), tag("Parser"));
        let names = [
            " parser ".to_owned(),
            "Unknown".to_owned(),
            "DOCS".to_owned(),
        ];

        assert_eq!(
            chosen(vec![docs.clone(), parser.clone()], &names),
            [docs, parser]
        );
    }

    #[test]
    fn a_reply_gives_the_names_of_its_json_object() {
        let content = [ContentBlock::Text {
            text: "Sure: {\"tags\": [\"Parser\"]}".to_owned(),
        }];

        assert_eq!(parse(&content), Some(vec!["Parser".to_owned()]));
        assert_eq!(
            parse(&[ContentBlock::Text {
                text: "none".to_owned()
            }]),
            None
        );
    }
}
