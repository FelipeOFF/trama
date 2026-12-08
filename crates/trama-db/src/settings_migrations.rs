//! The one-time changes the app still has to make to the settings files (#212), by name.

use rusqlite::OptionalExtension;

use crate::{Db, DbError};

/// The change that turns on the known agents that already have threads (L143).
pub const ENABLE_AGENTS_WITH_THREADS: &str = "enable-agents-with-threads";

/// The change that turns on Grok Build when it already has threads (L180), for a database where
/// [`ENABLE_AGENTS_WITH_THREADS`] already ran before Grok Build was a known agent.
pub const ENABLE_GROK_BUILD_WITH_THREADS: &str = "enable-grok-build-with-threads";

impl Db {
    /// Whether the change `name` is still to be made.
    pub fn settings_migration_pending(&self, name: &str) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx
                .query_row(
                    "SELECT 1 FROM settings_migrations WHERE name = ?1",
                    [name],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
    }

    /// Records that the change `name` was made, so it is not made again.
    pub fn finish_settings_migration(&mut self, name: &str) -> Result<(), DbError> {
        self.write(|tx, _| {
            tx.execute("DELETE FROM settings_migrations WHERE name = ?1", [name])?;
            Ok(())
        })
    }

    /// The providers of the instance's turns, each once, in order of id.
    pub fn turn_providers(&self) -> Result<Vec<String>, DbError> {
        self.read(|tx| {
            let mut statement =
                tx.prepare("SELECT DISTINCT provider_id FROM turns ORDER BY provider_id")?;
            let providers = statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            Ok(providers)
        })
    }
}
