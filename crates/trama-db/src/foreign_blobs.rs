//! The image bytes of another app's database (#193, L125): the Delta keeps the PNGs of its
//! threads in the `local_history_blobs` table of its `data.sqlite`, by the `oid` its CLI exports.
//!
//! It is the only direct read of the Delta's database, and only of the copy the import made. The
//! connection is read-only and applies the WAL: `immutable=1` would skip the WAL and miss the rows
//! the Delta wrote last.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::DbError;

/// The bytes of each blob the database holds, by its `oid` in hex. An `oid` without a row is
/// left out of the map.
///
/// The `oid` column may hold the hex text or the raw bytes; both match, in any case.
pub fn read_delta_blobs<'a>(
    database: &Path,
    oids: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<String, Vec<u8>>, DbError> {
    let conn = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut statement = conn.prepare(
        "SELECT contents FROM local_history_blobs WHERE oid IN (?1, ?2, ?3)
         AND contents IS NOT NULL LIMIT 1",
    )?;
    let mut found = BTreeMap::new();
    for oid in oids {
        if found.contains_key(oid) {
            continue;
        }
        let lower = oid.to_ascii_lowercase();
        let upper = oid.to_ascii_uppercase();
        let raw = decode_hex(oid);
        let contents: Option<Vec<u8>> = statement
            .query_row(rusqlite::params![lower, upper, raw], |row| row.get(0))
            .optional()?;
        if let Some(contents) = contents {
            found.insert(oid.to_owned(), contents);
        }
    }
    Ok(found)
}

/// The bytes of an even-length hex text.
fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}
