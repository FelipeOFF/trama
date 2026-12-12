//! Editing an earlier message of the person (L17, #141): the message that opened a turn and
//! everything after it make way for a new turn with the edited content, in one transaction.

use rusqlite::OptionalExtension;
use rusqlite::{Transaction, params};
use trama_core::{
    CommentGroup, ContentBlock, LeaseOwnerId, Message, MessageId, ModelRef, MutationVersion,
    QueuedMessage, Role, ThreadId, Timestamp, Turn, TurnId,
};

use crate::threads::{claim_version, load_thread};
use crate::turns::{
    MESSAGE_COLUMNS, ensure_accepts_prompt, load_message, open_turn_id, open_turn_with,
    read_message,
};
use crate::{Db, DbError, InvokedSkill, SubagentLimits, TurnEnvironments};

/// What the thread loses with any removed turn, first, as the session refers to its turns.
const RESET: [&str; 2] = [
    // The external agent's session saw the removed messages: the next turn opens a new one, with
    // the handoff of what is left.
    "DELETE FROM acp_sessions WHERE thread_id = ?1",
    // The state blocks the removed turns carried go to the agent again.
    "DELETE FROM thread_state_blocks WHERE thread_id = ?1",
];

/// What the removed turns take along, in the order the references allow: `?1` is the thread and
/// `?2` the index of its first removed turn.
const REMOVED: [&str; 15] = [
    "DELETE FROM thread_highlights WHERE message_id IN
     (SELECT id FROM messages WHERE turn_id IN ({turns}))",
    "DELETE FROM turn_checkout_threads WHERE turn_id IN ({turns})",
    "DELETE FROM turn_environments WHERE turn_id IN ({turns})",
    "DELETE FROM tool_environments WHERE turn_id IN ({turns})",
    "DELETE FROM skill_hooks_spent WHERE invocation_id IN
     (SELECT id FROM skill_invocations WHERE turn_id IN ({turns}))",
    "DELETE FROM skill_invocations WHERE turn_id IN ({turns})",
    "DELETE FROM tool_output_pages WHERE (thread_id, handle) IN
     (SELECT thread_id, handle FROM tool_outputs WHERE turn_id IN ({turns}))",
    "DELETE FROM tool_outputs WHERE turn_id IN ({turns})",
    "DELETE FROM thread_compactions WHERE turn_id IN ({turns})",
    "DELETE FROM request_usage WHERE turn_id IN ({turns})",
    "DELETE FROM agent_turn_costs WHERE turn_id IN ({turns})",
    "DELETE FROM send_now_requests WHERE turn_id IN ({turns})",
    "DELETE FROM queue_successors WHERE ended_turn_id IN ({turns}) OR next_turn_id IN ({turns})",
    "DELETE FROM messages WHERE turn_id IN ({turns})",
    "DELETE FROM turns WHERE id IN ({turns})",
];

const REMOVED_TURNS: &str = "SELECT id FROM turns WHERE thread_id = ?1 AND turn_index >= ?2";

/// What became of an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edited {
    /// The edited prompt opened a turn; the message is the edited one.
    Started(Box<(Turn, Message)>),
    /// The thread is a native child whose turn waits for a slot of the limits (L122): the
    /// prompts of the edited turn wait in its queue, the edited one last.
    Queued(QueuedMessage),
}

/// Who edits a native child, and within which limits its new turn takes a slot.
pub type EditLimits = Option<(SubagentLimits, LeaseOwnerId)>;

impl Db {
    /// Replaces the person's message `message`, which opened a turn of the thread, and every
    /// message after it with a new turn: the prompts that opened that turn before the message,
    /// then `content`. It returns the new turn and its last message, the edited one.
    ///
    /// Everything happens in one transaction, so a refusal leaves the thread as it was: a thread
    /// with an open turn refuses with [`DbError::EditWhileRunning`], a message that is not one of
    /// the person's opening prompts with [`DbError::MessageNotEditable`], and a message that is
    /// gone, such as one an earlier edit removed, with [`DbError::NotFound`]. An archived thread
    /// or one with its checkout unavailable refuses as a prompt does.
    pub fn edit_message(
        &mut self,
        thread: ThreadId,
        message: MessageId,
        content: Vec<ContentBlock>,
        model: impl Into<crate::ModelChoice>,
        expected: MutationVersion,
    ) -> Result<(Turn, Message), DbError> {
        match self.edit_message_in_limits(
            thread,
            message,
            content,
            model,
            expected,
            (None, None, None),
        )? {
            Edited::Started(started) => Ok(*started),
            Edited::Queued(queued) => Err(DbError::NotFound {
                entity: "turn",
                id: queued.id.to_string(),
            }),
        }
    }

    /// Edits a message of a thread that may be a native child: with `limits`, the new turn of a
    /// child opens only in a free slot, and otherwise waits in the queue for one (L122). A model
    /// the edit asked for takes the thread off the default model in the same write (L189), so an
    /// edit refused leaves the thread on it.
    pub fn edit_message_in_limits(
        &mut self,
        thread: ThreadId,
        message: MessageId,
        content: Vec<ContentBlock>,
        model: impl Into<crate::ModelChoice>,
        expected: MutationVersion,
        (limits, environments, skill): (
            EditLimits,
            Option<&TurnEnvironments>,
            Option<&InvokedSkill>,
        ),
    ) -> Result<Edited, DbError> {
        let choice = model.into();
        let model = &choice.model;
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_thread(tx, thread)?;
            ensure_accepts_prompt(tx, &current)?;
            if open_turn_id(tx, thread)?.is_some() {
                return Err(DbError::EditWhileRunning {
                    thread: thread.to_string(),
                });
            }
            let (index, mut contents) = editable(tx, thread, message)?;
            let waits = waits_for_slot(tx, thread, limits, now)?;
            claim_version(tx, thread, expected, now)?;
            remove_turns_from(tx, thread, index)?;
            contents.push(content);
            let metadata = (environments, skill);
            choice.apply(tx, thread)?;
            if let Some((parent, owner)) = waits {
                let queued = queue_edit(tx, (thread, parent), &contents, (model, owner), now)?;
                crate::queue::record_prompt_metadata(tx, queued.id, metadata)?;
                return Ok(Edited::Queued(queued));
            }
            open_edited_turn(tx, (thread, message), model, &contents, now, metadata)
        })
    }
}

impl Db {
    /// Takes back the person's turn that she interrupted before the agent answered (#196), as the
    /// reference's `interrupt_generation`: when `turn` is the thread's last turn, ended
    /// `cancelled` and holds no message of the agent, it goes away with what refers to it, and its
    /// comments go back to the thread's unsent comments, after the ones it has. It returns the
    /// content of the turn's prompts, for the draft to take back; `None` leaves the thread as it
    /// was, as for a turn that got an answer, one followed by another or one still open.
    pub fn withdraw_unanswered_turn(
        &mut self,
        thread: ThreadId,
        turn: TurnId,
    ) -> Result<Option<Vec<ContentBlock>>, DbError> {
        self.write(|tx, clock| {
            let current = load_thread(tx, thread)?;
            if open_turn_id(tx, thread)?.is_some() {
                return Ok(None);
            }
            let Some(index) = unanswered_last_turn(tx, thread, turn)? else {
                return Ok(None);
            };
            let Some(content) = unanswered_prompt(tx, turn)? else {
                return Ok(None);
            };
            claim_version(tx, thread, current.mutation_version, clock.now())?;
            remove_turns_from(tx, thread, index)?;
            let mut pending = crate::comment_drafts::read_pending(tx, thread)?;
            for group in delivered_groups(&content) {
                if !pending.iter().any(|current| current.same_chain(&group)) {
                    pending.push(group);
                }
            }
            crate::comment_drafts::write_pending(tx, thread, &pending)?;
            Ok(Some(content))
        })
    }
}

/// An unanswered turn holds a prompt and no assistant message.
fn unanswered_prompt(
    tx: &Transaction<'_>,
    turn: TurnId,
) -> Result<Option<Vec<ContentBlock>>, DbError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages WHERE turn_id = ?1 ORDER BY seq"
    ))?;
    let mut content = Vec::new();
    for row in statement.query_map([turn.as_bytes()], read_message)? {
        let message = row?.into_message()?.value;
        match message.role {
            Role::Assistant => return Ok(None),
            Role::User => content.extend(message.content),
            Role::System => {}
        }
    }
    Ok((!content.is_empty()).then_some(content))
}

/// The index of `turn` when it is the thread's last turn and ended cancelled.
fn unanswered_last_turn(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: TurnId,
) -> Result<Option<u32>, DbError> {
    let last: Option<(Vec<u8>, u32, String)> = tx
        .query_row(
            "SELECT id, turn_index, state FROM turns WHERE thread_id = ?1
             ORDER BY turn_index DESC LIMIT 1",
            [thread.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(last
        .filter(|(id, _, state)| {
            id.as_slice() == turn.as_bytes().as_slice() && state == "cancelled"
        })
        .map(|(_, index, _)| index))
}

/// The comment groups the prompts delivered.
fn delivered_groups(content: &[ContentBlock]) -> Vec<CommentGroup> {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Comments(comments) => Some(comments.groups.iter().cloned()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn open_edited_turn(
    tx: &Transaction<'_>,
    (thread, message): (ThreadId, MessageId),
    model: &ModelRef,
    contents: &[Vec<ContentBlock>],
    now: Timestamp,
    (environments, skill): (Option<&TurnEnvironments>, Option<&InvokedSkill>),
) -> Result<Edited, DbError> {
    let (turn, mut messages) = open_turn_with(tx, thread, model, contents, now)?;
    if let Some(skill) = skill {
        crate::skill_invocations::record_invocations(tx, &turn, std::slice::from_ref(skill), now)?;
    }
    crate::turn_environments::record_queued_in(tx, turn.id, environments)?;
    let edited = messages.pop().ok_or_else(|| DbError::NotFound {
        entity: "message",
        id: message.to_string(),
    })?;
    Ok(Edited::Started(Box::new((turn, edited))))
}

/// The parent of a native child whose edited turn must wait for a slot, as when the running
/// children fill a limit or others wait before it (L113), with who edits it.
fn waits_for_slot(
    tx: &Transaction<'_>,
    thread: ThreadId,
    limits: EditLimits,
    now: Timestamp,
) -> Result<Option<(ThreadId, LeaseOwnerId)>, DbError> {
    let Some((limits, owner)) = limits else {
        return Ok(None);
    };
    let Some(parent) = crate::children::native_parent(tx, thread)? else {
        return Ok(None);
    };
    let room = crate::subagent_queue::slot_free(tx, parent, limits, now)?;
    Ok((!room).then_some((parent, owner)))
}

/// Leaves the prompts of the edited turn in the child's queue, and the child in the queue of the
/// instance with the edit's model, claimed by `owner`. Returns the edited prompt's message.
fn queue_edit(
    tx: &Transaction<'_>,
    (thread, parent): (ThreadId, ThreadId),
    contents: &[Vec<ContentBlock>],
    (model, owner): (&ModelRef, LeaseOwnerId),
    now: Timestamp,
) -> Result<QueuedMessage, DbError> {
    let count = u32::try_from(contents.len())
        .map_err(|error| crate::stored::unknown("queued_messages.seq", error))?;
    // The edit replaces earlier history. Messages already waiting still come after it.
    let after_backlog = crate::queue::next_position(tx, thread)?;
    let offset = i64::from(after_backlog) + i64::from(count);
    tx.execute(
        "UPDATE queued_messages SET seq = seq + ?2 WHERE thread_id = ?1",
        params![thread.as_bytes(), offset],
    )?;
    let mut last = None;
    for (seq, content) in (0..count).zip(contents) {
        last = Some(crate::queue::enqueue_at(tx, thread, content, now, seq)?);
    }
    tx.execute(
        "UPDATE queued_messages SET seq = seq - ?2 + ?3 WHERE thread_id = ?1 AND seq >= ?2",
        params![thread.as_bytes(), offset, count],
    )?;
    let entry = crate::subagent_queue::Entry {
        model: Some(model),
        ..crate::subagent_queue::Entry::default()
    };
    let claim = Some((
        owner,
        crate::leases::after(now, crate::leases::UNCLAIMED_LEASE),
    ));
    crate::subagent_queue::queue_entry_in(tx, (thread, parent), entry, claim, now)?;
    let edited = last.ok_or_else(|| DbError::NotFound {
        entity: "message",
        id: thread.to_string(),
    })?;
    tx.execute(
        "UPDATE queued_messages SET native_edit = 1 WHERE id = ?1",
        [edited.id.as_bytes()],
    )?;
    Ok(edited)
}

/// The index of the turn the message opened and the contents of the prompts before it in that
/// turn, if the message is an opening prompt of the person in the thread.
fn editable(
    tx: &Transaction<'_>,
    thread: ThreadId,
    id: MessageId,
) -> Result<(u32, Vec<Vec<ContentBlock>>), DbError> {
    let message = load_message(tx, id)?;
    if message.thread_id != thread {
        return Err(DbError::NotFound {
            entity: "message",
            id: id.to_string(),
        });
    }
    let refused = || DbError::MessageNotEditable {
        message: id.to_string(),
    };
    if message.role != Role::User {
        return Err(refused());
    }
    let mut statement = tx.prepare(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages WHERE turn_id = ?1 AND seq < ?2 ORDER BY seq"
    ))?;
    let earlier = statement
        .query_map(
            params![message.turn_id.as_bytes(), message.seq],
            read_message,
        )?
        .map(|row| Ok(row?.into_message()?.value))
        .collect::<Result<Vec<Message>, DbError>>()?;
    if earlier.iter().any(|earlier| earlier.role != Role::User) {
        return Err(refused());
    }
    let index = tx.query_row(
        "SELECT turn_index FROM turns WHERE id = ?1",
        [message.turn_id.as_bytes()],
        |row| row.get(0),
    )?;
    Ok((
        index,
        earlier.into_iter().map(|message| message.content).collect(),
    ))
}

/// Removes the thread's turns from the index on, with what refers to them. The person's read
/// mark falls back to the last turn left, so a turn that ends at a removed index is unread.
fn remove_turns_from(tx: &Transaction<'_>, thread: ThreadId, index: u32) -> Result<(), DbError> {
    for statement in RESET {
        tx.execute(statement, [thread.as_bytes()])?;
    }
    for statement in REMOVED {
        tx.execute(
            &statement.replace("{turns}", REMOVED_TURNS),
            params![thread.as_bytes(), index],
        )?;
    }
    tx.execute(
        "UPDATE thread_reads SET seen_turn = CASE WHEN ?2 = 0 THEN NULL ELSE ?2 - 1 END
         WHERE thread_id = ?1 AND seen_turn >= ?2",
        params![thread.as_bytes(), index],
    )?;
    Ok(())
}
