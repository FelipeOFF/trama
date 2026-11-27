//! The tags of the instance (#145, L27): each with a name and one of eight colors, and the threads
//! each one is applied to.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{Tag, TagColor, TagId, ThreadId};

use crate::threads::{family, load_thread};
use crate::{Db, DbError};

/// Why a tag cannot have a name, with the reference's texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TagNameRefusal {
    #[error("Enter a name for the tag.")]
    Empty,
    #[error("Another tag already has this name.")]
    Taken,
}

/// The tags of the instance, the oldest first, and the tags of each thread that has one, in the
/// same order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadTags {
    pub tags: Vec<Tag>,
    pub applied: HashMap<ThreadId, Vec<TagId>>,
}

impl ThreadTags {
    /// The tags of the thread, in the order of the instance's tags.
    pub fn of(&self, thread: ThreadId) -> &[TagId] {
        self.applied.get(&thread).map_or(&[], Vec::as_slice)
    }

    /// The tag with the id.
    pub fn tag(&self, id: TagId) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.id == id)
    }
}

fn read_tag(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Vec<u8>, String, String)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn into_tag((id, name, color): (Vec<u8>, String, String)) -> Result<Tag, DbError> {
    Ok(Tag {
        id: TagId::from_bytes(&id)?,
        name,
        color: TagColor::parse(&color).unwrap_or(TagColor::Gray),
    })
}

fn tags(tx: &Transaction<'_>) -> Result<Vec<Tag>, DbError> {
    let mut statement =
        tx.prepare("SELECT id, name, color FROM tags ORDER BY created_at, rowid")?;
    let rows = statement.query_map([], read_tag)?;
    rows.map(|row| into_tag(row?)).collect()
}

fn load_tag(tx: &Transaction<'_>, id: TagId) -> Result<Tag, DbError> {
    let row = tx
        .query_row(
            "SELECT id, name, color FROM tags WHERE id = ?1",
            [id.as_bytes()],
            read_tag,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "tag",
            id: id.to_string(),
        })?;
    into_tag(row)
}

/// The name trimmed, if no other tag has it in any case.
fn free_name(tx: &Transaction<'_>, name: &str, except: Option<TagId>) -> Result<String, DbError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(TagNameRefusal::Empty.into());
    }
    let except = except.map(|id| id.as_bytes().to_vec());
    let taken = tx
        .query_row(
            "SELECT 1 FROM tags WHERE name = ?1 COLLATE NOCASE AND id IS NOT ?2",
            params![name, except],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if taken {
        return Err(TagNameRefusal::Taken.into());
    }
    Ok(name.to_owned())
}

fn insert_tag(tx: &Transaction<'_>, name: &str, color: TagColor, at: i64) -> Result<Tag, DbError> {
    let name = free_name(tx, name, None)?;
    let id = TagId::new();
    tx.execute(
        "INSERT INTO tags (id, name, color, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id.as_bytes(), name, color.as_str(), at],
    )?;
    Ok(Tag { id, name, color })
}

/// Applies the tags to the thread and returns the ones it did not have yet.
fn apply(
    tx: &Transaction<'_>,
    thread: ThreadId,
    tags: &[TagId],
    at: i64,
) -> Result<Vec<TagId>, DbError> {
    let mut added = Vec::new();
    for tag in tags {
        let inserted = tx.execute(
            "INSERT INTO thread_tags (thread_id, tag_id, applied_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (thread_id, tag_id) DO NOTHING",
            params![thread.as_bytes(), tag.as_bytes(), at],
        )?;
        if inserted == 1 {
            added.push(*tag);
        }
    }
    Ok(added)
}

fn tags_of(tx: &Transaction<'_>, thread: ThreadId) -> Result<Vec<TagId>, DbError> {
    let mut statement = tx.prepare(
        "SELECT tags.id FROM thread_tags JOIN tags ON tags.id = thread_tags.tag_id
         WHERE thread_tags.thread_id = ?1 ORDER BY tags.created_at, tags.rowid",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?;
    rows.map(|row| Ok(TagId::from_bytes(&row?)?)).collect()
}

impl Db {
    /// The tags of the instance and the threads each one is applied to.
    pub fn thread_tags(&self) -> Result<ThreadTags, DbError> {
        self.read(|tx| {
            let tags = tags(tx)?;
            let mut statement = tx.prepare(
                "SELECT thread_tags.thread_id, thread_tags.tag_id FROM thread_tags
                 JOIN tags ON tags.id = thread_tags.tag_id
                 ORDER BY tags.created_at, tags.rowid",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            let mut applied: HashMap<ThreadId, Vec<TagId>> = HashMap::new();
            for row in rows {
                let (thread, tag) = row?;
                applied
                    .entry(ThreadId::from_bytes(&thread)?)
                    .or_default()
                    .push(TagId::from_bytes(&tag)?);
            }
            Ok(ThreadTags { tags, applied })
        })
    }

    /// Creates a tag with the name, trimmed, and the color. A blank name, or one another tag has
    /// in any case, is refused.
    pub fn create_tag(&mut self, name: &str, color: TagColor) -> Result<Tag, DbError> {
        self.write(|tx, clock| insert_tag(tx, name, color, clock.now().as_millis()))
    }

    /// Renames the tag, with the refusals of [`Db::create_tag`].
    pub fn rename_tag(&mut self, tag: TagId, name: &str) -> Result<Tag, DbError> {
        self.write(|tx, _| {
            load_tag(tx, tag)?;
            let name = free_name(tx, name, Some(tag))?;
            tx.execute(
                "UPDATE tags SET name = ?2 WHERE id = ?1",
                params![tag.as_bytes(), name],
            )?;
            load_tag(tx, tag)
        })
    }

    /// Gives the tag another color.
    pub fn set_tag_color(&mut self, tag: TagId, color: TagColor) -> Result<Tag, DbError> {
        self.write(|tx, _| {
            load_tag(tx, tag)?;
            tx.execute(
                "UPDATE tags SET color = ?2 WHERE id = ?1",
                params![tag.as_bytes(), color.as_str()],
            )?;
            load_tag(tx, tag)
        })
    }

    /// Deletes the tag and takes it off every thread, which stay; returns those threads.
    pub fn delete_tag(&mut self, tag: TagId) -> Result<Vec<ThreadId>, DbError> {
        self.write(|tx, _| {
            load_tag(tx, tag)?;
            let threads = {
                let mut statement =
                    tx.prepare("SELECT thread_id FROM thread_tags WHERE tag_id = ?1")?;
                let rows = statement.query_map([tag.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?;
                rows.map(|row| Ok(ThreadId::from_bytes(&row?)?))
                    .collect::<Result<Vec<_>, DbError>>()?
            };
            tx.execute(
                "DELETE FROM thread_tags WHERE tag_id = ?1",
                [tag.as_bytes()],
            )?;
            tx.execute("DELETE FROM tags WHERE id = ?1", [tag.as_bytes()])?;
            Ok(threads)
        })
    }

    /// Applies the tag to the thread, or takes it off; returns whether the thread changed.
    pub fn set_thread_tag(
        &mut self,
        thread: ThreadId,
        tag: TagId,
        applied: bool,
    ) -> Result<bool, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            load_tag(tx, tag)?;
            if applied {
                return Ok(!apply(tx, thread, &[tag], clock.now().as_millis())?.is_empty());
            }
            let removed = tx.execute(
                "DELETE FROM thread_tags WHERE thread_id = ?1 AND tag_id = ?2",
                params![thread.as_bytes(), tag.as_bytes()],
            )?;
            Ok(removed == 1)
        })
    }

    /// Applies the tags to the thread and returns the ones it did not have yet. A tag that no
    /// longer exists is left out.
    pub fn add_thread_tags(
        &mut self,
        thread: ThreadId,
        tags: &[TagId],
    ) -> Result<Vec<TagId>, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let mut existing = Vec::with_capacity(tags.len());
            for tag in tags {
                if load_tag(tx, *tag).is_ok() {
                    existing.push(*tag);
                }
            }
            apply(tx, thread, &existing, clock.now().as_millis())
        })
    }

    /// Applies every tag of the thread to all the threads below it, at any depth ("Apply Tag to
    /// Subthreads"), and returns the ones that changed.
    pub fn apply_tags_to_subthreads(&mut self, thread: ThreadId) -> Result<Vec<ThreadId>, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let tags = tags_of(tx, thread)?;
            let at = clock.now().as_millis();
            let mut changed = Vec::new();
            for below in family(tx, thread)?.into_iter().filter(|id| *id != thread) {
                if !apply(tx, below, &tags, at)?.is_empty() {
                    changed.push(below);
                }
            }
            Ok(changed)
        })
    }

    /// The first tag with the color, or a new one named after it, as the reference's color
    /// shortcuts: "Orange", or "Orange 2" when another tag already has the name.
    pub fn ensure_color_tag(&mut self, color: TagColor) -> Result<Tag, DbError> {
        self.write(|tx, clock| {
            let found = tags(tx)?.into_iter().find(|tag| tag.color == color);
            if let Some(tag) = found {
                return Ok(tag);
            }
            let at = clock.now().as_millis();
            let mut count = 1;
            loop {
                let name = if count == 1 {
                    color.label().to_owned()
                } else {
                    format!("{} {count}", color.label())
                };
                match insert_tag(tx, &name, color, at) {
                    Err(DbError::TagName(TagNameRefusal::Taken)) => count += 1,
                    other => return other,
                }
            }
        })
    }
}
