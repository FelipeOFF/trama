//! Migrations do banco local.
//!
//! A versão do schema fica no próprio banco, em `PRAGMA user_version`, e cada migration aplicada
//! deixa uma linha em `schema_migrations`. Cada migration roda na sua própria transação
//! `BEGIN IMMEDIATE`, que confere a versão de novo antes de aplicar.

use rusqlite::{Connection, TransactionBehavior, params};
use trama_core::Clock;

use crate::DbError;

/// Uma mudança de schema, aplicada uma vez e na ordem da versão.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// A versão de schema que o banco passa a ter depois desta migration.
    pub version: u32,
    /// Nome curto, gravado em `schema_migrations`.
    pub name: &'static str,
    pub sql: &'static str,
}

/// Todas as migrations que este binário conhece, em ordem.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "base",
        sql: include_str!("../migrations/0001_base.sql"),
    },
    Migration {
        version: 2,
        name: "workspaces",
        sql: include_str!("../migrations/0002_workspaces.sql"),
    },
    Migration {
        version: 3,
        name: "threads",
        sql: include_str!("../migrations/0003_threads.sql"),
    },
    Migration {
        version: 4,
        name: "turns",
        sql: include_str!("../migrations/0004_turns.sql"),
    },
    Migration {
        version: 5,
        name: "queue",
        sql: include_str!("../migrations/0005_queue.sql"),
    },
    Migration {
        version: 6,
        name: "repositories",
        sql: include_str!("../migrations/0006_repositories.sql"),
    },
    Migration {
        version: 7,
        name: "trees",
        sql: include_str!("../migrations/0007_trees.sql"),
    },
    Migration {
        version: 8,
        name: "tree_checkout",
        sql: include_str!("../migrations/0008_tree_checkout.sql"),
    },
    Migration {
        version: 9,
        name: "mount_disk_heads",
        sql: include_str!("../migrations/0009_mount_disk_heads.sql"),
    },
];

/// A versão de schema mais nova que este binário conhece.
pub const SCHEMA_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

pub(crate) fn user_version(conn: &Connection) -> Result<u32, DbError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// Aplica as migrations pendentes e devolve a versão final do schema.
pub(crate) fn apply(conn: &mut Connection, clock: &dyn Clock) -> Result<u32, DbError> {
    for migration in MIGRATIONS {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Outra conexão pode ter migrado entre a abertura e esta transação.
        let current = user_version(&tx)?;
        if current > SCHEMA_VERSION {
            return Err(DbError::SchemaTooNew {
                found: current,
                supported: SCHEMA_VERSION,
            });
        }
        if current >= migration.version {
            continue;
        }
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![migration.version, migration.name, clock.now().as_millis()],
        )?;
        tx.pragma_update(None, "user_version", migration.version)?;
        tx.commit()?;
    }
    user_version(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_start_at_one_and_have_no_gaps() {
        for (index, migration) in MIGRATIONS.iter().enumerate() {
            assert_eq!(migration.version as usize, index + 1, "{}", migration.name);
        }
        assert_eq!(SCHEMA_VERSION as usize, MIGRATIONS.len());
    }
}
