//! The image bytes of another app's database (#193, L125): the Delta keeps the PNGs of its
//! threads in the `local_history_blobs` table of its `data.sqlite`, by the `oid` its CLI exports.
//!
//! It is the only direct read of the Delta's database, and only of the copy the import made. The
//! connection is read-only and applies the WAL: `immutable=1` would skip the WAL and miss the rows
//! the Delta wrote last.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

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
    let wanted: BTreeMap<_, _> = oids
        .into_iter()
        .filter(|oid| {
            !oid.is_empty()
                && oid.len().is_multiple_of(2)
                && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .map(|oid| (oid, oid.to_ascii_lowercase()))
        .collect();
    let keys = serde_json::json!(wanted.values().collect::<Vec<_>>()).to_string();
    // The Delta index starts with history_key, so searching for every oid would rescan the table.
    let mut statement = conn.prepare(
        "SELECT lower(CASE typeof(oid) WHEN 'blob' THEN hex(oid) ELSE oid END) AS hex_oid,
                contents FROM local_history_blobs
         WHERE contents IS NOT NULL AND hex_oid IN (SELECT value FROM json_each(?1))",
    )?;
    let mut rows = statement.query([keys])?;
    let mut by_hex = BTreeMap::<String, Vec<u8>>::new();
    while let Some(row) = rows.next()? {
        by_hex.entry(row.get(0)?).or_insert(row.get(1)?);
    }
    Ok(wanted
        .into_iter()
        .filter_map(|(oid, hex)| Some((oid.to_owned(), by_hex.get(&hex)?.clone())))
        .collect())
}
