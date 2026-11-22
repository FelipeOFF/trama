//! O estado de cada ambiente remoto (R17, J46), pelo nome do ambiente nas settings: a chave do
//! host aceita e quando o último teste rodou. A definição e o caminho do checkout ficam nas
//! settings.

use rusqlite::params;
use trama_core::Timestamp;

use crate::{Db, DbError};

/// O que o banco guarda de um ambiente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentState {
    /// O nome do ambiente, o da chave `environments.<nome>`.
    pub name: String,
    /// A chave do host que a pessoa aceitou, numa linha do `known_hosts`.
    pub host_key: Option<String>,
    /// Quando o último teste do ambiente rodou.
    pub last_tested_at: Option<Timestamp>,
}

impl Db {
    /// O estado de cada ambiente que tem algum, em ordem de nome.
    pub fn environment_states(&self) -> Result<Vec<EnvironmentState>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT name, host_key, last_tested_at FROM environment_state ORDER BY name",
            )?;
            let rows = statement.query_map([], |row| {
                Ok(EnvironmentState {
                    name: row.get(0)?,
                    host_key: row.get(1)?,
                    last_tested_at: row.get::<_, Option<i64>>(2)?.map(Timestamp::from_millis),
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Grava a chave do host que a pessoa aceitou para o ambiente, no lugar da que havia.
    pub fn accept_host_key(&mut self, name: &str, host_key: &str) -> Result<(), DbError> {
        self.write(|tx, _| {
            tx.execute(
                "INSERT INTO environment_state (name, host_key) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET host_key = excluded.host_key",
                params![name, host_key],
            )?;
            Ok(())
        })
    }

    /// Grava que o teste do ambiente rodou agora.
    pub fn record_environment_test(&mut self, name: &str) -> Result<(), DbError> {
        self.write(|tx, clock| {
            tx.execute(
                "INSERT INTO environment_state (name, last_tested_at) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET last_tested_at = excluded.last_tested_at",
                params![name, clock.now().as_millis()],
            )?;
            Ok(())
        })
    }

    /// Apaga o estado do ambiente e diz se havia um.
    pub fn forget_environment(&mut self, name: &str) -> Result<bool, DbError> {
        self.write(|tx, _| {
            Ok(tx.execute("DELETE FROM environment_state WHERE name = ?1", [name])? > 0)
        })
    }
}
