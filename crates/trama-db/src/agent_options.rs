//! The options a thread chose for its external agent (#183): the mode, the thinking level and the
//! other config options the agent announces (G10), which go to the agent before the thread's next
//! prompt on it.

use rusqlite::params;
use trama_core::ThreadId;

use crate::threads::load_thread;
use crate::{Db, DbError};

/// The value the thread chose for a config option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentOptionValue {
    /// One of the choices of a list, by its `value`.
    Select(String),
    /// On or off.
    Boolean(bool),
}

impl Db {
    /// The options the thread chose for the agent `provider`, by `config_id`, in that order.
    pub fn agent_options(
        &self,
        thread: ThreadId,
        provider: &str,
    ) -> Result<Vec<(String, AgentOptionValue)>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let mut statement = tx.prepare(
                "SELECT config_id, kind, value FROM thread_agent_options
                 WHERE thread_id = ?1 AND provider = ?2 ORDER BY config_id",
            )?;
            let rows = statement.query_map(params![thread.as_bytes(), provider], |row| {
                let kind: String = row.get(1)?;
                let value: String = row.get(2)?;
                let value = if kind == "boolean" {
                    AgentOptionValue::Boolean(value == "true")
                } else {
                    AgentOptionValue::Select(value)
                };
                Ok((row.get::<_, String>(0)?, value))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Keeps the value the thread chose for the agent's option, in place of the one it had.
    pub fn set_agent_option(
        &mut self,
        thread: ThreadId,
        provider: &str,
        config_id: &str,
        value: &AgentOptionValue,
    ) -> Result<(), DbError> {
        let (kind, text) = match value {
            AgentOptionValue::Select(value) => ("select", value.clone()),
            AgentOptionValue::Boolean(value) => ("boolean", value.to_string()),
        };
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            tx.execute(
                "INSERT INTO thread_agent_options (thread_id, provider, config_id, kind, value)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (thread_id, provider, config_id) DO UPDATE SET
                     kind = excluded.kind, value = excluded.value",
                params![thread.as_bytes(), provider, config_id, kind, text],
            )?;
            Ok(())
        })
    }
}
