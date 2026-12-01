//! The tags of the instance (#145, L27): each with a name and one of eight colors, and the threads
//! each one is applied to.

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{Tag, TagColor, TagId, ThreadId, tag_name_key};

use crate::threads::{FAMILY_CTE, load_thread};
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
    /// The tag each color shortcut applies, once a click chose it (#160).
    pub color_shortcuts: HashMap<TagColor, TagId>,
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

    /// The tag the color shortcut applies, if a click already chose one that still exists.
    pub fn color_shortcut(&self, color: TagColor) -> Option<TagId> {
        self.color_shortcuts.get(&color).copied()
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
    let key = tag_name_key(name);
    let mut statement = tx.prepare("SELECT name FROM tags WHERE id IS NOT ?1")?;
    let names = statement.query_map([except], |row| row.get::<_, String>(0))?;
    for other in names {
        if tag_name_key(&other?) == key {
            return Err(TagNameRefusal::Taken.into());
        }
    }
    Ok(name.to_owned())
}

pub fn insert_tag(
    tx: &Transaction<'_>,
    name: &str,
    color: TagColor,
    at: i64,
) -> Result<Tag, DbError> {
    let name = name.trim().to_owned();
    let id = TagId::new();
    tx.execute(
        "INSERT INTO tags (id, name, color, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id.as_bytes(), name, color.as_str(), at],
    )?;
    Ok(Tag { id, name, color })
}

pub fn apply(tx: &Transaction<'_>, thread: ThreadId, tag: TagId, at: i64) -> Result<bool, DbError> {
    let inserted = tx.execute(
        "INSERT INTO thread_tags (thread_id, tag_id, applied_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (thread_id, tag_id) DO NOTHING",
        params![thread.as_bytes(), tag.as_bytes(), at],
    )?;
    Ok(inserted == 1)
}

fn remove(tx: &Transaction<'_>, thread: ThreadId, tag: TagId) -> Result<bool, DbError> {
    let removed = tx.execute(
        "DELETE FROM thread_tags WHERE thread_id = ?1 AND tag_id = ?2",
        params![thread.as_bytes(), tag.as_bytes()],
    )?;
    Ok(removed == 1)
}

fn toggle(tx: &Transaction<'_>, thread: ThreadId, tag: TagId, at: i64) -> Result<(), DbError> {
    if !remove(tx, thread, tag)? {
        apply(tx, thread, tag, at)?;
    }
    Ok(())
}

fn color_shortcuts(tx: &Transaction<'_>) -> Result<HashMap<TagColor, TagId>, DbError> {
    let mut statement = tx.prepare("SELECT color, tag_id FROM tag_color_shortcuts")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    let mut shortcuts = HashMap::new();
    for row in rows {
        let (color, tag) = row?;
        if let Some(color) = TagColor::parse(&color) {
            shortcuts.insert(color, TagId::from_bytes(&tag)?);
        }
    }
    Ok(shortcuts)
}

/// The tag of the color shortcut, as the reference's `ensure_color_shortcut`: the tag the shortcut
/// already applies; else the tag named after the color, when it has the color; else a new tag of
/// the color, named after it with the first free number ("Orange 2"). Returns the tag and whether
/// the shortcut or the tags changed.
fn color_tag(tx: &Transaction<'_>, color: TagColor, at: i64) -> Result<(Tag, bool), DbError> {
    let known = tags(tx)?;
    if let Some(id) = color_shortcuts(tx)?.get(&color)
        && let Some(tag) = known.iter().find(|tag| tag.id == *id)
    {
        return Ok((tag.clone(), false));
    }
    let label = tag_name_key(color.label());
    let tag = match known.iter().find(|tag| tag_name_key(&tag.name) == label) {
        Some(tag) if tag.color == color => tag.clone(),
        _ => {
            let used: HashSet<String> = known.iter().map(|tag| tag_name_key(&tag.name)).collect();
            let mut count = 1;
            let mut name = color.label().to_owned();
            while used.contains(&tag_name_key(&name)) {
                count += 1;
                name = format!("{} {count}", color.label());
            }
            insert_tag(tx, &name, color, at)?
        }
    };
    tx.execute(
        "INSERT INTO tag_color_shortcuts (color, tag_id) VALUES (?1, ?2)
         ON CONFLICT (color) DO UPDATE SET tag_id = excluded.tag_id",
        params![color.as_str(), tag.id.as_bytes()],
    )?;
    Ok((tag, true))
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
            Ok(ThreadTags {
                tags,
                applied,
                color_shortcuts: color_shortcuts(tx)?,
            })
        })
    }

    /// Creates a tag with the name, trimmed, and the color. A blank name, or one another tag has
    /// in any case, is refused.
    pub fn create_tag(&mut self, name: &str, color: TagColor) -> Result<Tag, DbError> {
        self.write(|tx, clock| {
            let name = free_name(tx, name, None)?;
            insert_tag(tx, &name, color, clock.now().as_millis())
        })
    }

    /// Updates the name and color in one write, with the refusals of [`Db::create_tag`].
    pub fn update_tag(&mut self, tag: TagId, name: &str, color: TagColor) -> Result<Tag, DbError> {
        self.write(|tx, _| {
            load_tag(tx, tag)?;
            let name = free_name(tx, name, Some(tag))?;
            tx.execute(
                "UPDATE tags SET name = ?2, color = ?3 WHERE id = ?1",
                params![tag.as_bytes(), name, color.as_str()],
            )?;
            Ok(Tag {
                id: tag,
                name,
                color,
            })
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
            tx.execute(
                "DELETE FROM tag_color_shortcuts WHERE tag_id = ?1",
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
                apply(tx, thread, tag, clock.now().as_millis())
            } else {
                remove(tx, thread, tag)
            }
        })
    }

    /// Toggles an existing tag on the thread. Returns whether the thread changed.
    pub fn toggle_thread_tag(&mut self, thread: ThreadId, tag: TagId) -> Result<bool, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            match load_tag(tx, tag) {
                Ok(_) => toggle(tx, thread, tag, clock.now().as_millis())?,
                Err(DbError::NotFound { .. }) => return Ok(false),
                Err(error) => return Err(error),
            }
            Ok(true)
        })
    }

    /// Toggles the tag of the color shortcut on the thread, choosing or making it first as
    /// [`color_tag`] says. Returns whether the shortcut or the tags changed.
    pub fn toggle_color_tag(&mut self, thread: ThreadId, color: TagColor) -> Result<bool, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let at = clock.now().as_millis();
            let (tag, created) = color_tag(tx, color, at)?;
            toggle(tx, thread, tag.id, at)?;
            Ok(created)
        })
    }

    /// Reads the catalog without fetching the tags applied to every thread.
    pub fn tags(&self) -> Result<Vec<Tag>, DbError> {
        self.read(tags)
    }

    /// Lists the tags of one thread without reading the rest of the catalog.
    pub fn tags_for_thread(&self, thread: ThreadId) -> Result<Vec<Tag>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT tags.id, tags.name, tags.color FROM thread_tags
                 JOIN tags ON tags.id = thread_tags.tag_id
                 WHERE thread_tags.thread_id = ?1 ORDER BY tags.created_at, tags.rowid",
            )?;
            let rows = statement.query_map([thread.as_bytes()], read_tag)?;
            rows.map(|row| into_tag(row?)).collect()
        })
    }

    /// Applies model suggestions, creating new names. A known tag keeps its identity even if
    /// renamed while the model was working. A known tag deleted in that time is left out.
    pub fn apply_suggested_tags(
        &mut self,
        thread: ThreadId,
        names: &[String],
        offered: &[Tag],
    ) -> Result<(Vec<Tag>, bool, bool), DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let at = clock.now().as_millis();
            let catalog = tags(tx)?;
            let by_id: HashMap<_, _> = catalog.iter().map(|tag| (tag.id, tag)).collect();
            let by_name: HashMap<_, _> = catalog
                .iter()
                .map(|tag| (tag_name_key(&tag.name), tag))
                .collect();
            let offered: HashMap<_, _> = offered
                .iter()
                .map(|tag| (tag_name_key(&tag.name), tag.id))
                .collect();
            let mut colors = [0; TagColor::ALL.len()];
            for tag in &catalog {
                colors[tag.color as usize] += 1;
            }
            let mut seen_names = HashSet::new();
            let mut seen_ids = HashSet::new();
            let mut chosen = Vec::new();
            let mut added = false;
            let mut created = false;
            for name in names {
                let key = tag_name_key(name);
                if key.is_empty() || !seen_names.insert(key.clone()) {
                    continue;
                }
                let tag = if let Some(id) = offered.get(&key) {
                    let Some(tag) = by_id.get(id) else { continue };
                    (*tag).clone()
                } else if let Some(tag) = by_name.get(&key) {
                    (*tag).clone()
                } else {
                    let color = TagColor::ALL
                        .into_iter()
                        .min_by_key(|color| colors[*color as usize])
                        .unwrap_or(TagColor::Orange);
                    colors[color as usize] += 1;
                    created = true;
                    insert_tag(tx, name, color, at)?
                };
                if seen_ids.insert(tag.id) {
                    added |= apply(tx, thread, tag.id, at)?;
                    chosen.push(tag);
                }
            }
            Ok((chosen, added, created))
        })
    }

    /// Applies every tag of the thread to all the threads below it, at any depth ("Apply Tag to
    /// Subthreads"), and returns the ones that changed.
    pub fn apply_tags_to_subthreads(&mut self, thread: ThreadId) -> Result<Vec<ThreadId>, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let sql = format!(
                "{FAMILY_CTE}
                 INSERT INTO thread_tags (thread_id, tag_id, applied_at)
                 SELECT family.id, parent_tags.tag_id, ?3
                 FROM family CROSS JOIN thread_tags AS parent_tags
                 WHERE family.id != ?1 AND parent_tags.thread_id = ?1
                 ON CONFLICT (thread_id, tag_id) DO NOTHING
                 RETURNING thread_id"
            );
            let mut statement = tx.prepare(&sql)?;
            let rows = statement.query_map(
                params![thread.as_bytes(), true, clock.now().as_millis()],
                |row| row.get::<_, Vec<u8>>(0),
            )?;
            let mut seen = HashSet::new();
            let mut changed = Vec::new();
            for row in rows {
                let id = ThreadId::from_bytes(&row?)?;
                if seen.insert(id) {
                    changed.push(id);
                }
            }
            Ok(changed)
        })
    }
}
