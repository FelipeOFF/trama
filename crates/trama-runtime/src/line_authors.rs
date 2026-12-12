//! Line authorship (#209, L151): who wrote each line of a file in the Trama.
//!
//! A provider's edit tools record each write with the text it replaced, as the thread's and the
//! turn's. An ACP agent writes to the disk on its own, so its turn is attributed when it closes,
//! from the tree's states at its start and at its end. The person's saves from the file editor
//! are recorded as the person's, also while an ACP turn is open (L163).

use std::path::{Path, PathBuf};

use trama_core::{ThreadId, Turn, TurnId};
use trama_db::{LineAuthor, LineWriter};
use trama_tools::Seen;

use crate::bridge::Bridge;
use crate::instance_events::InstanceEvents;
use crate::runtime::Inner;
use crate::{InstanceEvent, Runtime, RuntimeError};

/// Records the writes and removals among what a tool call saw, as the thread's in the turn. A
/// failure stays in the log: the call already happened.
pub async fn record_tool_writes(
    db: &Bridge,
    events: &InstanceEvents,
    (thread, turn): (ThreadId, Option<TurnId>),
    seen: &[Seen],
) {
    let writes: Vec<(PathBuf, Option<String>, Option<String>)> = seen
        .iter()
        .filter(|seen| seen.written)
        .filter_map(|seen| {
            let text = |bytes: &Vec<u8>| String::from_utf8(bytes.clone()).ok();
            match &seen.content {
                Some(content) => Some((
                    seen.path.clone(),
                    seen.before.as_ref().and_then(text),
                    Some(text(content)?),
                )),
                None => Some((seen.path.clone(), None, None)),
            }
        })
        .collect();
    if writes.is_empty() {
        return;
    }
    let author = LineAuthor::Thread { thread, turn };
    let paths = writes.iter().map(|(path, _, _)| path.clone()).collect();
    let recorded = db
        .run(move |db| {
            for (path, before, after) in &writes {
                match after {
                    Some(after) => db.record_line_write(path, before.as_deref(), after, author)?,
                    None => db.forget_line_authors(path)?,
                }
            }
            Ok(())
        })
        .await;
    match recorded {
        Ok(()) => events.send(InstanceEvent::LineAuthorsChanged { paths }),
        Err(error) => tracing::warn!(%error, "line authors of the tool call not recorded"),
    }
}

/// When an ACP turn closes: what changed in the thread's checkouts during the turn is the agent's,
/// except the lines someone else wrote in the Trama meanwhile. A failure stays in the log.
pub async fn acp_closed(inner: &Inner, turn: &Turn) {
    let id = turn.id;
    match inner.db.run(move |db| db.attribute_turn(id)).await {
        Ok(paths) if paths.is_empty() => {}
        Ok(paths) => inner
            .events
            .send(InstanceEvent::LineAuthorsChanged { paths }),
        Err(error) => tracing::warn!(%error, "line authors of the ACP turn not recorded"),
    }
}

/// The path as the tools see it, through symbolic links, which the store keys by; the path given
/// when it does not exist.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

impl Runtime {
    /// Records the person's save of the file at the absolute `path` from the file editor:
    /// `before` is what the disk held just before (none for a new file), and the lines that
    /// differ in `after` are the person's.
    pub async fn record_person_write(
        &self,
        path: PathBuf,
        before: Option<String>,
        after: String,
    ) -> Result<(), RuntimeError> {
        let path = real(&path);
        let recorded = path.clone();
        self.inner
            .db
            .run(move |db| {
                db.record_line_write(&recorded, before.as_deref(), &after, LineAuthor::Person)
            })
            .await?;
        self.inner
            .events
            .send(InstanceEvent::LineAuthorsChanged { paths: vec![path] });
        Ok(())
    }

    /// Who wrote each line of `current`, the text of the file at the absolute `path` now; none
    /// for a line nobody wrote in the Trama, or changed outside it since.
    pub async fn line_authors(
        &self,
        path: PathBuf,
        current: String,
    ) -> Result<Vec<Option<LineWriter>>, RuntimeError> {
        let path = real(&path);
        self.inner
            .db
            .run(move |db| db.line_authors(&path, &current))
            .await
    }
}
