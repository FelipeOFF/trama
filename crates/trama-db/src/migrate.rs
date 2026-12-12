//! Migrations do banco local.
//!
//! A versão do schema fica no próprio banco, em `PRAGMA user_version`, e cada migration aplicada
//! deixa uma linha em `schema_migrations`. Cada migration roda na sua própria transação
//! `BEGIN IMMEDIATE`, que confere a versão de novo antes de aplicar.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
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
        name: "failure_categories",
        sql: include_str!("../migrations/0008_failure_categories.sql"),
    },
    Migration {
        version: 9,
        name: "model_effort",
        sql: include_str!("../migrations/0009_model_effort.sql"),
    },
    Migration {
        version: 10,
        name: "acp_sessions",
        sql: include_str!("../migrations/0010_acp_sessions.sql"),
    },
    Migration {
        version: 11,
        name: "turn_leases",
        sql: include_str!("../migrations/0011_turn_leases.sql"),
    },
    Migration {
        version: 12,
        name: "tool_outputs",
        sql: include_str!("../migrations/0012_tool_outputs.sql"),
    },
    Migration {
        version: 13,
        name: "thread_compactions",
        sql: include_str!("../migrations/0013_thread_compactions.sql"),
    },
    Migration {
        version: 14,
        name: "queue_successors",
        sql: include_str!("../migrations/0014_queue_successors.sql"),
    },
    Migration {
        version: 15,
        name: "send_now_requests",
        sql: include_str!("../migrations/0015_send_now_requests.sql"),
    },
    Migration {
        version: 16,
        name: "thread_children",
        sql: include_str!("../migrations/0016_thread_children.sql"),
    },
    Migration {
        version: 17,
        name: "thread_metadata",
        sql: include_str!("../migrations/0017_thread_metadata.sql"),
    },
    Migration {
        version: 18,
        name: "skill_invocations",
        sql: include_str!("../migrations/0018_skill_invocations.sql"),
    },
    Migration {
        version: 19,
        name: "skill_hooks",
        sql: include_str!("../migrations/0019_skill_hooks.sql"),
    },
    Migration {
        version: 20,
        name: "thread_settings",
        sql: include_str!("../migrations/0020_thread_settings.sql"),
    },
    Migration {
        version: 21,
        name: "usage",
        sql: include_str!("../migrations/0021_usage.sql"),
    },
    Migration {
        version: 22,
        name: "environment_state",
        sql: include_str!("../migrations/0022_environment_state.sql"),
    },
    Migration {
        version: 23,
        name: "compaction_usage",
        sql: include_str!("../migrations/0023_compaction_usage.sql"),
    },
    Migration {
        version: 24,
        name: "cache_prints",
        sql: include_str!("../migrations/0024_cache_prints.sql"),
    },
    Migration {
        version: 25,
        name: "turn_environments",
        sql: include_str!("../migrations/0025_turn_environments.sql"),
    },
    Migration {
        version: 26,
        name: "agent_usage",
        sql: include_str!("../migrations/0026_agent_usage.sql"),
    },
    Migration {
        version: 27,
        name: "usage_review",
        sql: include_str!("../migrations/0027_usage_review.sql"),
    },
    Migration {
        version: 28,
        name: "agent_provisional_usage",
        sql: include_str!("../migrations/0028_agent_provisional_usage.sql"),
    },
    Migration {
        version: 29,
        name: "queued_environments",
        sql: include_str!("../migrations/0029_queued_environments.sql"),
    },
    Migration {
        version: 30,
        name: "turn_checkout_threads",
        sql: include_str!("../migrations/0030_turn_checkout_threads.sql"),
    },
    Migration {
        version: 31,
        name: "virtual_workspaces",
        sql: include_str!("../migrations/0031_virtual_workspaces.sql"),
    },
    Migration {
        version: 32,
        name: "external_edits",
        sql: include_str!("../migrations/0032_external_edits.sql"),
    },
    Migration {
        version: 33,
        name: "isolated_checkouts",
        sql: include_str!("../migrations/0033_isolated_checkouts.sql"),
    },
    Migration {
        version: 34,
        name: "external_edit_writes",
        sql: include_str!("../migrations/0034_external_edit_writes.sql"),
    },
    Migration {
        version: 35,
        name: "thread_state_blocks",
        sql: include_str!("../migrations/0035_thread_state_blocks.sql"),
    },
    Migration {
        version: 36,
        name: "thread_reads",
        sql: include_str!("../migrations/0036_thread_reads.sql"),
    },
    Migration {
        version: 37,
        name: "no_project_workspaces",
        sql: include_str!("../migrations/0037_no_project_workspaces.sql"),
    },
    Migration {
        version: 38,
        name: "thread_forks",
        sql: include_str!("../migrations/0038_thread_forks.sql"),
    },
    Migration {
        version: 39,
        name: "tool_outputs_per_thread",
        sql: include_str!("../migrations/0039_tool_outputs_per_thread.sql"),
    },
    Migration {
        version: 40,
        name: "pending_forks",
        sql: include_str!("../migrations/0040_pending_forks.sql"),
    },
    Migration {
        version: 41,
        name: "thread_marks",
        sql: include_str!("../migrations/0041_thread_marks.sql"),
    },
    Migration {
        version: 42,
        name: "thread_title_override",
        sql: include_str!("../migrations/0042_thread_title_override.sql"),
    },
    Migration {
        version: 43,
        name: "thread_order",
        sql: include_str!("../migrations/0043_thread_order.sql"),
    },
    Migration {
        version: 44,
        name: "sidebar_order",
        sql: include_str!("../migrations/0044_sidebar_order.sql"),
    },
    Migration {
        version: 45,
        name: "tags",
        sql: include_str!("../migrations/0045_tags.sql"),
    },
    Migration {
        version: 46,
        name: "inbox_notifications",
        sql: include_str!("../migrations/0046_inbox_notifications.sql"),
    },
    Migration {
        version: 47,
        name: "thread_highlights",
        sql: include_str!("../migrations/0047_thread_highlights.sql"),
    },
    Migration {
        version: 48,
        name: "thread_attachments",
        sql: include_str!("../migrations/0048_thread_attachments.sql"),
    },
    Migration {
        version: 49,
        name: "manual_compactions",
        sql: include_str!("../migrations/0049_manual_compactions.sql"),
    },
    Migration {
        version: 50,
        name: "land_threads",
        sql: include_str!("../migrations/0050_land_threads.sql"),
    },
    Migration {
        version: 51,
        name: "land_consistency",
        sql: include_str!("../migrations/0051_land_consistency.sql"),
    },
    Migration {
        version: 52,
        name: "merge_skill_threads",
        sql: include_str!("../migrations/0052_merge_skill_threads.sql"),
    },
    Migration {
        version: 53,
        name: "turn_image_warning",
        sql: include_str!("../migrations/0053_turn_image_warning.sql"),
    },
    Migration {
        version: 54,
        name: "auto_tag_usage",
        sql: include_str!("../migrations/0054_auto_tag_usage.sql"),
    },
    Migration {
        version: 55,
        name: "tool_durations",
        sql: include_str!("../migrations/0055_tool_durations.sql"),
    },
    Migration {
        version: 56,
        name: "tag_color_shortcuts",
        sql: include_str!("../migrations/0056_tag_color_shortcuts.sql"),
    },
    Migration {
        version: 57,
        name: "turn_summaries_and_bookmarks",
        sql: include_str!("../migrations/0057_turn_summaries_and_bookmarks.sql"),
    },
    Migration {
        version: 58,
        name: "palette_ask_usage",
        sql: include_str!("../migrations/0058_palette_ask_usage.sql"),
    },
    Migration {
        version: 59,
        name: "thread_compaction_modes",
        sql: include_str!("../migrations/0059_thread_compaction_modes.sql"),
    },
    Migration {
        version: 60,
        name: "comment_drafts",
        sql: include_str!("../migrations/0060_comment_drafts.sql"),
    },
    Migration {
        version: 61,
        name: "native_subagents",
        sql: include_str!("../migrations/0061_native_subagents.sql"),
    },
    Migration {
        version: 62,
        name: "imported_threads",
        sql: include_str!("../migrations/0062_imported_threads.sql"),
    },
    Migration {
        version: 63,
        name: "imported_read_only",
        sql: include_str!("../migrations/0063_imported_read_only.sql"),
    },
    Migration {
        version: 64,
        name: "file_pane_states",
        sql: include_str!("../migrations/0064_file_pane_states.sql"),
    },
    Migration {
        version: 65,
        name: "turn_versions",
        sql: include_str!("../migrations/0065_turn_versions.sql"),
    },
    Migration {
        version: 66,
        name: "turn_version_moments",
        sql: include_str!("../migrations/0066_turn_version_moments.sql"),
    },
    Migration {
        version: 67,
        name: "settings_migrations",
        sql: include_str!("../migrations/0067_settings_migrations.sql"),
    },
    Migration {
        version: 68,
        name: "unlock_delta_known_agents",
        sql: include_str!("../migrations/0068_unlock_delta_known_agents.sql"),
    },
    Migration {
        version: 69,
        name: "known_agent_grok_build",
        sql: include_str!("../migrations/0069_known_agent_grok_build.sql"),
    },
    Migration {
        version: 70,
        name: "metered_api_usage",
        sql: include_str!("../migrations/0070_metered_api_usage.sql"),
    },
    Migration {
        version: 71,
        name: "thread_agent_options",
        sql: include_str!("../migrations/0071_thread_agent_options.sql"),
    },
    Migration {
        version: 72,
        name: "thread_model_defaults",
        sql: include_str!("../migrations/0072_thread_model_defaults.sql"),
    },
    Migration {
        version: 73,
        name: "thread_model_default_effort",
        sql: include_str!("../migrations/0073_thread_model_default_effort.sql"),
    },
    Migration {
        version: 74,
        name: "diff_seen_files",
        sql: include_str!("../migrations/0074_diff_seen_files.sql"),
    },
    Migration {
        version: 75,
        name: "diff_bases_and_seen_per_base",
        sql: include_str!("../migrations/0075_diff_bases_and_seen_per_base.sql"),
    },
    Migration {
        version: 76,
        name: "line_authors",
        sql: include_str!("../migrations/0076_line_authors.sql"),
    },
];

/// A versão de schema mais nova que este binário conhece.
pub const SCHEMA_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

pub(crate) fn user_version(conn: &Connection) -> Result<u32, DbError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// Aplica as migrations pendentes e devolve a versão final do schema.
///
/// As foreign keys ficam desligadas enquanto as migrations rodam, como pede o procedimento da
/// `SQLite` para refazer uma tabela que outras referenciam, e voltam ligadas no fim. Antes do
/// commit, cada migration confere que nenhuma linha aponta para uma linha que não existe; se
/// alguma apontar, ela não é gravada.
pub(crate) fn apply(conn: &mut Connection, clock: &dyn Clock) -> Result<u32, DbError> {
    // O pragma não tem efeito dentro de uma transação.
    conn.pragma_update(None, "foreign_keys", false)?;
    let applied = MIGRATIONS
        .iter()
        .try_for_each(|migration| apply_one(conn, clock, migration));
    let restored = conn.pragma_update(None, "foreign_keys", true);
    applied?;
    restored?;
    user_version(conn)
}

fn apply_one(
    conn: &mut Connection,
    clock: &dyn Clock,
    migration: &Migration,
) -> Result<(), DbError> {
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
        return reopen_model_efforts(tx, current, migration);
    }
    if migration.version != 66 || !has_turn_version_moments(&tx)? {
        tx.execute_batch(migration.sql)?;
    }
    if let Some(table) = broken_reference(&tx)? {
        return Err(DbError::BrokenReference {
            version: migration.version,
            table,
        });
    }
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![migration.version, migration.name, clock.now().as_millis()],
    )?;
    tx.pragma_update(None, "user_version", migration.version)?;
    tx.commit()?;
    Ok(())
}

// Builds de desenvolvimento da 0073 guardavam um nível para Default, sem id de modelo.
fn reopen_model_efforts(
    tx: Transaction<'_>,
    current: u32,
    migration: &Migration,
) -> Result<(), DbError> {
    if current == 73 && migration.version == 73 {
        tx.execute_batch(migration.sql)?;
        tx.commit()?;
    }
    Ok(())
}

/// Bancos abertos durante o #205 podem já ter recebido a coluna pela migration 0065.
fn has_turn_version_moments(conn: &Connection) -> Result<bool, DbError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('turn_versions') WHERE name = 'moment')",
        [],
        |row| row.get(0),
    )?)
}

/// A tabela da primeira linha que aponta para uma linha que não existe, se houver uma.
fn broken_reference(conn: &Connection) -> Result<Option<String>, DbError> {
    Ok(conn
        .query_row("PRAGMA foreign_key_check", [], |row| row.get(0))
        .optional()?)
}

#[cfg(test)]
#[path = "migrate_tests.rs"]
mod tests;
