//! Line authorship (#209, L151): who wrote each line of a file.
//!
//! Each write of an agent or of the person compares the file with the text it had before and
//! records the writer of the lines the write changed; the other lines keep their authors, shifted
//! as lines are inserted or deleted above them. The store keeps, by absolute path, the text its
//! lines describe. When the file holds something else, the lines that differ were changed outside
//! the Trama and have no author.
//!
//! An ACP agent writes to the disk on its own, so its turn is attributed at its end
//! ([`Db::attribute_turn`]), from the tree's state at the turn's start and at its end: what changed
//! in between is the agent's, except the lines someone else wrote in the Trama during the turn,
//! as the person from the editor (L163).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use similar::{Algorithm, DiffOp, TextDiff};
use trama_core::{CheckoutId, ThreadId, Timestamp, TreeId, TurnId};
use trama_sync::Content;

use crate::turn_versions::{VersionFile, states};
use crate::turns::load_turn;
use crate::{Db, DbError, Heads, TurnMoment, batch};

/// How long a line diff may take before it settles for a coarser one.
const DIFF_TIMEOUT: Duration = Duration::from_secs(1);

/// Who wrote a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineAuthor {
    /// The person, from the file editor.
    Person,
    /// A thread's agent, in the turn when it is known.
    Thread {
        thread: ThreadId,
        turn: Option<TurnId>,
    },
}

/// The writer of a line as the file pane shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineWriter {
    pub author: LineAuthor,
    /// The thread's title; none for the person or a thread without title.
    pub title: Option<String>,
    /// When the line was written.
    pub at: Timestamp,
}

/// One file changed by a tool call. No `after` means the file can no longer carry authors.
#[derive(Debug)]
pub struct LineWrite {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// A line's author and when it wrote the line, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Written {
    author: LineAuthor,
    at: Timestamp,
}

/// Compare the same text whether it came from disk or the editor buffer.
fn normalized(text: &str) -> Cow<'_, str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The lines of the text, each with its line break, as the diff splits them.
fn line_count(text: &str) -> usize {
    normalized(text).split_inclusive('\n').count()
}

/// The values of the lines of `new`, carried from the lines of `old` that the change kept; the
/// lines it inserted or replaced take `fill`.
pub fn carry_lines<T: Clone>(old: &str, values: &[T], new: &str, fill: &T) -> Vec<T> {
    let (old, new) = (normalized(old), normalized(new));
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(DIFF_TIMEOUT)
        .diff_lines(old.as_ref(), new.as_ref());
    let mut carried = Vec::with_capacity(new.split_inclusive('\n').count());
    for op in diff.ops() {
        match *op {
            DiffOp::Equal { old_index, len, .. } => {
                carried.extend(
                    (old_index..old_index + len)
                        .map(|index| values.get(index).cloned().unwrap_or_else(|| fill.clone())),
                );
            }
            DiffOp::Delete { .. } => {}
            DiffOp::Insert { new_len, .. } | DiffOp::Replace { new_len, .. } => {
                carried.extend(std::iter::repeat_n(fill.clone(), new_len));
            }
        }
    }
    carried
}

/// The file's stored text and the authors of its lines.
struct Stored {
    content: String,
    lines: Vec<Option<Written>>,
}

impl Stored {
    /// The authors of the lines of `text`: those of the stored text where the lines are the same,
    /// none where they differ.
    fn onto(&self, text: &str) -> Vec<Option<Written>> {
        carry_lines(&self.content, &self.lines, text, &None)
    }
}

impl Db {
    /// Records a write of the file at the absolute `path`: the lines that differ between `before`,
    /// what the file held just before the write (none for a new file), and `after` are the
    /// author's; the others keep theirs. Lines of `before` that differ from the stored text were
    /// changed outside the Trama and have no author.
    pub fn record_line_write(
        &mut self,
        path: &Path,
        before: Option<&str>,
        after: &str,
        author: LineAuthor,
    ) -> Result<(), DbError> {
        let key = key(path);
        self.write(|tx, clock| record_write(tx, &key, before, after, author, clock.now()))
    }

    /// Records the writes and removals of one tool call together.
    pub fn record_line_writes(
        &mut self,
        writes: &[LineWrite],
        author: LineAuthor,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            for write in writes {
                let key = key(&write.path);
                if let Some(after) = &write.after {
                    record_write(tx, &key, write.before.as_deref(), after, author, now)?;
                } else {
                    erase(tx, &key)?;
                }
            }
            Ok(())
        })
    }

    /// Forgets the authors of the file at the absolute `path`, as when it is deleted.
    pub fn forget_line_authors(&mut self, path: &Path) -> Result<(), DbError> {
        let key = key(path);
        self.write(|tx, _| erase(tx, &key))
    }

    /// The writer of each line of `current`, the file at the absolute `path` as it is now; none
    /// for a line nobody wrote in the Trama, or changed outside it since.
    pub fn line_authors(
        &self,
        path: &Path,
        current: &str,
    ) -> Result<Vec<Option<LineWriter>>, DbError> {
        let key = key(path);
        self.read(|tx| {
            let Some(stored) = load(tx, &key)? else {
                return Ok(vec![None; line_count(current)]);
            };
            let lines = stored.onto(current);
            let threads: Vec<ThreadId> = lines
                .iter()
                .flatten()
                .filter_map(|written| match written.author {
                    LineAuthor::Thread { thread, .. } => Some(thread),
                    LineAuthor::Person => None,
                })
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let titles = titles(tx, &threads)?;
            Ok(lines
                .into_iter()
                .map(|written| {
                    written.map(|written| LineWriter {
                        title: match written.author {
                            LineAuthor::Thread { thread, .. } => {
                                titles.get(&thread).cloned().flatten()
                            }
                            LineAuthor::Person => None,
                        },
                        author: written.author,
                        at: written.at,
                    })
                })
                .collect())
        })
    }

    /// The files, among the absolute `paths`, that the person saved from the editor at or after
    /// `since`.
    pub fn person_wrote_since(
        &self,
        paths: &[PathBuf],
        since: Timestamp,
    ) -> Result<HashSet<PathBuf>, DbError> {
        let keys: Vec<String> = paths.iter().map(|path| key(path)).collect();
        self.read(|tx| {
            let values: Vec<&dyn ToSql> = keys.iter().map(|key| key as &dyn ToSql).collect();
            let found = batch::select(
                tx,
                "SELECT path FROM line_authorship WHERE person_at >= ? AND path IN ({list})",
                &[&since.as_millis()],
                &values,
                |row| row.get::<_, String>(0),
            )?;
            Ok(found.into_iter().map(PathBuf::from).collect())
        })
    }

    /// Attributes to the turn's agent the lines that changed in each checkout between the tree's
    /// state at the turn's start and at its end: the agent wrote to the disk on its own. A line
    /// someone else wrote in the Trama during the turn keeps its author. A checkout the turn did
    /// not record at both moments is left as it is. Returns the absolute paths of the files whose
    /// authors changed.
    pub fn attribute_turn(&mut self, turn: TurnId) -> Result<Vec<PathBuf>, DbError> {
        let changes = self.read(|tx| {
            let thread = load_turn(tx, turn)?.thread_id;
            let mut changes = Vec::new();
            for Recorded {
                checkout,
                start,
                end,
            } in recorded(tx, turn)?
            {
                if start == end {
                    continue;
                }
                let root = crate::sync::checkout_root(tx, checkout)?;
                let before = self.version_files(tx, start.0, &start.1)?;
                let after = self.version_files(tx, end.0, &end.1)?;
                changes.extend(changed_files(&root, &before, &after));
            }
            Ok((thread, start_of(tx, turn)?, changes))
        })?;
        let (thread, Some(started), changes) = changes else {
            return Ok(Vec::new());
        };
        let author = LineAuthor::Thread {
            thread,
            turn: Some(turn),
        };
        self.write(|tx, clock| {
            let now = clock.now();
            for change in &changes {
                let key = key(&change.path);
                let Some(after) = &change.after else {
                    erase(tx, &key)?;
                    continue;
                };
                let lines = turn_lines(
                    load(tx, &key)?.as_ref(),
                    change.before.as_deref(),
                    after,
                    Written { author, at: now },
                    started,
                );
                save(tx, &key, after, &lines, None, now)?;
            }
            Ok(changes.into_iter().map(|change| change.path).collect())
        })
    }
}

fn record_write(
    tx: &Transaction<'_>,
    key: &str,
    before: Option<&str>,
    after: &str,
    author: LineAuthor,
    now: Timestamp,
) -> Result<(), DbError> {
    let known = match before {
        Some(before) => load(tx, key)?.map_or_else(
            || vec![None; line_count(before)],
            |stored| stored.onto(before),
        ),
        None => Vec::new(),
    };
    let written = Some(Written { author, at: now });
    let lines = carry_lines(before.unwrap_or_default(), &known, after, &written);
    let person = (author == LineAuthor::Person).then_some(now);
    save(tx, key, after, &lines, person, now)
}

/// The authors of the lines of `after`, the file at the end of an agent's turn that started at
/// `started`: the lines that changed since `before` are the agent's, unless someone else wrote them
/// in the Trama during the turn; the other lines keep their authors.
fn turn_lines(
    stored: Option<&Stored>,
    before: Option<&str>,
    after: &str,
    agent: Written,
    started: Timestamp,
) -> Vec<Option<Written>> {
    // `None` marks a line that changed since the stored text, whose author the turn decides.
    let known: Vec<Option<Option<Written>>> = match stored {
        Some(stored) => {
            let wrapped: Vec<Option<Option<Written>>> =
                stored.lines.iter().copied().map(Some).collect();
            carry_lines(&stored.content, &wrapped, after, &None)
        }
        None => vec![None; line_count(after)],
    };
    let before = before.unwrap_or_default();
    let changed = carry_lines(before, &vec![false; line_count(before)], after, &true);
    known
        .into_iter()
        .zip(changed)
        .map(|(known, changed)| match (changed, known) {
            (true, Some(Some(other))) if other.at >= started && other.author != agent.author => {
                Some(other)
            }
            (true, _) => Some(agent),
            (false, known) => known.flatten(),
        })
        .collect()
}

fn changed_files(root: &Path, before: &[VersionFile], after: &[VersionFile]) -> Vec<LineWrite> {
    let mut before: BTreeMap<&str, &VersionFile> = before
        .iter()
        .map(|version| (version.file.path.as_str(), version))
        .collect();
    let mut changes: Vec<_> = after
        .iter()
        .filter_map(|version| {
            let path = &version.file.path;
            let old = before.remove(path.as_str());
            if old.is_some_and(|old| {
                old.hash == version.hash && old.file.content.kind() == version.file.content.kind()
            }) {
                return None;
            }
            Some(LineWrite {
                path: root.join(path),
                before: old.and_then(text),
                after: text(version),
            })
        })
        .collect();
    changes.extend(before.keys().map(|path| LineWrite {
        path: root.join(path),
        before: None,
        after: None,
    }));
    changes
}

fn text(version: &VersionFile) -> Option<String> {
    match &version.file.content {
        Content::Text(text) if !text.contains('\0') => Some(text.clone()),
        _ => None,
    }
}

/// A recorded state of a checkout's tree.
type State = (TreeId, Heads);

/// A checkout's states at the start and at the end of a turn.
struct Recorded {
    checkout: CheckoutId,
    start: State,
    end: State,
}

/// The states the turn recorded at its start and at its end, by checkout.
fn recorded(tx: &Transaction<'_>, turn: TurnId) -> Result<Vec<Recorded>, DbError> {
    let mut starts = BTreeMap::new();
    let mut ends = BTreeMap::new();
    for (checkout, moment, tree, heads) in states(tx, turn)? {
        let moments = match moment {
            TurnMoment::Start => &mut starts,
            TurnMoment::End => &mut ends,
        };
        moments.insert(checkout, (tree, heads));
    }
    Ok(starts
        .into_iter()
        .filter_map(|(checkout, start)| {
            Some(Recorded {
                checkout,
                start,
                end: ends.remove(&checkout)?,
            })
        })
        .collect())
}

/// When the turn recorded its first state at its start.
fn start_of(tx: &Transaction<'_>, turn: TurnId) -> Result<Option<Timestamp>, DbError> {
    let at: Option<i64> = tx.query_row(
        "SELECT MIN(recorded_at) FROM turn_versions WHERE turn_id = ?1 AND moment = 'start'",
        [turn.as_bytes()],
        |row| row.get(0),
    )?;
    Ok(at.map(Timestamp::from_millis))
}

/// The path as the store keys it.
fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The thread titles, by thread.
fn titles(
    tx: &Transaction<'_>,
    threads: &[ThreadId],
) -> Result<BTreeMap<ThreadId, Option<String>>, DbError> {
    let ids: Vec<Vec<u8>> = threads
        .iter()
        .map(|thread| thread.as_bytes().to_vec())
        .collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    let rows = batch::select(
        tx,
        "SELECT id, title FROM threads WHERE id IN ({list})",
        &[],
        &values,
        |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    rows.into_iter()
        .map(|(id, title)| Ok((ThreadId::from_bytes(&id)?, title)))
        .collect()
}

/// The stored text of the file and the authors of its lines.
fn load(tx: &Transaction<'_>, key: &str) -> Result<Option<Stored>, DbError> {
    let content: Option<String> = tx
        .query_row(
            "SELECT content FROM line_authorship WHERE path = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    let Some(content) = content else {
        return Ok(None);
    };
    let mut lines = vec![None; line_count(&content)];
    let mut statement = tx.prepare(
        "SELECT first_line, lines, thread_id, turn_id, written_at FROM line_authors
         WHERE path = ?1",
    )?;
    let rows = statement.query_map([key], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, Option<Vec<u8>>>(2)?,
            row.get::<_, Option<Vec<u8>>>(3)?,
            row.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (first, count, thread, turn, at) = row?;
        let author = match thread {
            None => LineAuthor::Person,
            Some(thread) => LineAuthor::Thread {
                thread: ThreadId::from_bytes(&thread)?,
                turn: turn.as_deref().map(TurnId::from_bytes).transpose()?,
            },
        };
        let written = Some(Written {
            author,
            at: Timestamp::from_millis(at),
        });
        let first = usize::try_from(first).unwrap_or(usize::MAX);
        let count = usize::try_from(count).unwrap_or(0);
        for line in lines.iter_mut().skip(first).take(count) {
            *line = written;
        }
    }
    Ok(Some(Stored { content, lines }))
}

/// Replaces the stored text of the file and the authors of its lines, in runs. `person` is when
/// the person last saved it; none keeps the time stored.
fn save(
    tx: &Transaction<'_>,
    key: &str,
    content: &str,
    lines: &[Option<Written>],
    person: Option<Timestamp>,
    now: Timestamp,
) -> Result<(), DbError> {
    tx.execute("DELETE FROM line_authors WHERE path = ?1", [key])?;
    tx.execute(
        "INSERT INTO line_authorship (path, content, person_at, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (path) DO UPDATE SET
             content = excluded.content,
             person_at = COALESCE(excluded.person_at, line_authorship.person_at),
             updated_at = excluded.updated_at",
        params![
            key,
            content,
            person.map(Timestamp::as_millis),
            now.as_millis()
        ],
    )?;
    let mut statement = tx.prepare(
        "INSERT INTO line_authors (path, first_line, lines, thread_id, turn_id, written_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for (first, count, written) in runs(lines) {
        let (thread, turn) = match written.author {
            LineAuthor::Person => (None, None),
            LineAuthor::Thread { thread, turn } => (
                Some(thread.as_bytes().to_vec()),
                turn.map(|turn| turn.as_bytes().to_vec()),
            ),
        };
        statement.execute(params![
            key,
            i64::try_from(first).unwrap_or(i64::MAX),
            i64::try_from(count).unwrap_or(i64::MAX),
            thread,
            turn,
            written.at.as_millis()
        ])?;
    }
    Ok(())
}

/// The runs of consecutive lines with the same author and time: the first line, the count and the
/// writer.
fn runs(lines: &[Option<Written>]) -> Vec<(usize, usize, Written)> {
    let mut runs: Vec<(usize, usize, Written)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(written) = line else {
            continue;
        };
        match runs.last_mut() {
            Some((first, count, last)) if *first + *count == index && last == written => {
                *count += 1;
            }
            _ => runs.push((index, 1, *written)),
        }
    }
    runs
}

/// Forgets the file's text and authors.
fn erase(tx: &Transaction<'_>, key: &str) -> Result<(), DbError> {
    tx.execute("DELETE FROM line_authors WHERE path = ?1", [key])?;
    tx.execute("DELETE FROM line_authorship WHERE path = ?1", [key])?;
    Ok(())
}
