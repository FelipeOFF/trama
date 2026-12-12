//! Line authorship (#209, L151): who wrote each line of a file in the Trama.
//!
//! A provider's edit tools record each write with the text it replaced, as the thread's and the
//! turn's. An ACP agent writes to the disk on its own, so its turn is attributed when it closes,
//! from the tree's states at its start and at its end. The person's saves from the file editor
//! are recorded as the person's, also while an ACP turn is open (L163).

use std::path::{Path, PathBuf};

use trama_core::{ThreadId, Turn, TurnId};
use trama_db::{LineAuthor, LineWrite, LineWriter};
use trama_tools::Seen;

use crate::bridge::Bridge;
use crate::instance_events::InstanceEvents;
use crate::runtime::Inner;
use crate::{InstanceEvent, Runtime, RuntimeError};

/// Records the writes and removals before the tool releases its edit reservation. This also
/// orders attribution when separate runtime processes write to the same workspace.
pub fn record_tool_writes(
    db: &Bridge,
    events: &InstanceEvents,
    (thread, turn): (ThreadId, Option<TurnId>),
    seen: &[Seen],
) {
    let writes: Vec<LineWrite> = seen
        .iter()
        .filter(|seen| seen.written)
        .map(|seen| LineWrite {
            path: seen.path.clone(),
            before: seen.before.as_deref().and_then(text),
            after: seen.content.as_deref().and_then(text),
        })
        .collect();
    if writes.is_empty() {
        return;
    }
    let author = LineAuthor::Thread { thread, turn };
    let paths = writes.iter().map(|write| write.path.clone()).collect();
    let recorded = db
        .enqueue(move |db| db.record_line_writes(&writes, author))
        .and_then(|reply| Ok(reply.blocking_recv().map_err(|_| RuntimeError::Stopped)??));
    match recorded {
        Ok(()) => events.send(InstanceEvent::LineAuthorsChanged { paths }),
        Err(error) => tracing::warn!(%error, "line authors of the tool call not recorded"),
    }
}

fn text(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.contains('\0')).then(|| text.to_owned())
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
    /// Records an editor save on its blocking I/O thread, before it releases the edit reservation.
    /// `before` and `after` are the disk text immediately before and after the save.
    pub fn record_person_write(
        &self,
        path: PathBuf,
        before: String,
        after: String,
    ) -> Result<(), RuntimeError> {
        let path = real(&path);
        let recorded = path.clone();
        self.inner
            .db
            .enqueue(move |db| {
                db.record_line_write(&recorded, Some(&before), &after, LineAuthor::Person)
            })?
            .blocking_recv()
            .map_err(|_| RuntimeError::Stopped)??;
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
