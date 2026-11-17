use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use trama_core::{Clock, DatabaseId, Timestamp};

use crate::DbError;
use crate::migrate::{self, SCHEMA_VERSION};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// O banco local do Trama: uma conexão SQLite configurada e migrada.
#[derive(Debug)]
pub struct Db {
    pub(crate) conn: Connection,
    clock: Box<dyn Clock>,
}

/// Identidade e versão do banco local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseInfo {
    /// Id do banco, gerado quando o banco foi criado.
    pub id: DatabaseId,
    /// Quando o banco foi criado.
    pub created_at: Timestamp,
    /// A versão de schema gravada no banco.
    pub schema_version: u32,
}

/// Os pragmas que a conexão do banco usa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionSettings {
    /// O modo de journal, sempre `wal`.
    pub journal_mode: String,
    /// Se as foreign keys estão ligadas, sempre `true`.
    pub foreign_keys: bool,
}

impl Db {
    /// Abre o banco no caminho dado, criando o arquivo se ele não existir.
    ///
    /// Um banco com schema mais novo que [`SCHEMA_VERSION`] é recusado com
    /// [`DbError::SchemaTooNew`] antes de qualquer escrita, e o arquivo fica intacto. Nos outros
    /// casos a conexão liga WAL e foreign keys, aplica as migrations pendentes e grava a
    /// identidade do banco se ele for novo.
    pub fn open(path: &Path, clock: impl Clock + 'static) -> Result<Self, DbError> {
        refuse_newer_schema(path)?;
        let mut conn = Connection::open(path)?;
        configure(&conn)?;
        migrate::apply(&mut conn, &clock)?;
        let mut db = Self {
            conn,
            clock: Box::new(clock),
        };
        db.write(|tx, clock| {
            tx.execute(
                "INSERT INTO database (singleton, id, created_at) VALUES (1, ?1, ?2)
                 ON CONFLICT (singleton) DO NOTHING",
                params![DatabaseId::new().as_bytes(), clock.now().as_millis()],
            )?;
            Ok(())
        })?;
        Ok(db)
    }

    /// A identidade, a data de criação e a versão de schema do banco.
    pub fn info(&self) -> Result<DatabaseInfo, DbError> {
        let (id, created_at): (Vec<u8>, i64) = self.conn.query_row(
            "SELECT id, created_at FROM database WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(DatabaseInfo {
            id: DatabaseId::from_bytes(&id)?,
            created_at: Timestamp::from_millis(created_at),
            schema_version: migrate::user_version(&self.conn)?,
        })
    }

    /// Os pragmas em vigor na conexão.
    pub fn settings(&self) -> Result<ConnectionSettings, DbError> {
        Ok(ConnectionSettings {
            journal_mode: self
                .conn
                .pragma_query_value(None, "journal_mode", |row| row.get(0))?,
            foreign_keys: self
                .conn
                .pragma_query_value(None, "foreign_keys", |row| row.get(0))?,
        })
    }

    /// O instante atual, pelo relógio do banco.
    pub(crate) fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// Roda uma mutação numa transação `BEGIN IMMEDIATE`, que reserva a escrita já no início.
    ///
    /// O commit só acontece se a closure terminar sem erro; com erro, nada fica gravado.
    pub(crate) fn write<T>(
        &mut self,
        mutation: impl FnOnce(&Transaction<'_>, &dyn Clock) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = mutation(&tx, self.clock.as_ref())?;
        tx.commit()?;
        Ok(value)
    }

    /// Roda as leituras numa transação de leitura: todas veem o mesmo instante do banco, mesmo
    /// que outra conexão grave no meio.
    pub(crate) fn read<T>(
        &self,
        reads: impl FnOnce(&Transaction<'_>) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        let value = reads(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Grava, numa transação `BEGIN IMMEDIATE`, o que uma leitura precisou acertar sem mudar o
    /// conteúdo lógico, como um payload evoluído até a versão atual.
    ///
    /// Recebe `&self` porque roda depois de uma leitura; sem erro, faz o commit.
    pub(crate) fn rewrite(
        &self,
        change: impl FnOnce(&Transaction<'_>) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        change(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

/// Lê a versão de schema de um banco que já existe sem escrever nada nele.
///
/// A conexão é só de leitura para não fazer checkpoint de um WAL alheio ao fechar.
fn refuse_newer_schema(path: &Path) -> Result<(), DbError> {
    if !path.exists() {
        return Ok(());
    }
    let probe = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let found = migrate::user_version(&probe)?;
    if found > SCHEMA_VERSION {
        return Err(DbError::SchemaTooNew {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(())
}

fn configure(conn: &Connection) -> Result<(), DbError> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    let journal: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if !journal.eq_ignore_ascii_case("wal") {
        return Err(DbError::Pragma {
            pragma: "journal_mode",
            expected: "wal",
            actual: journal,
        });
    }
    conn.pragma_update(None, "foreign_keys", true)?;
    let foreign_keys: bool = conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    if !foreign_keys {
        return Err(DbError::Pragma {
            pragma: "foreign_keys",
            expected: "on",
            actual: "off".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::ErrorCode;
    use trama_core::FixedClock;

    use super::*;

    #[test]
    fn write_reserves_the_database_before_the_first_statement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trama.db");
        let mut db = Db::open(&path, FixedClock::at(Timestamp::from_millis(0))).unwrap();

        db.write(|_tx, _clock| {
            // Nada foi escrito ainda: só um BEGIN IMMEDIATE já segura a escrita.
            let other = Connection::open(&path).unwrap();
            other.busy_timeout(Duration::ZERO).unwrap();
            let error = other.execute_batch("BEGIN IMMEDIATE").unwrap_err();
            assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_read_sees_one_instant_of_the_database_even_if_another_connection_writes_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trama.db");
        let db = Db::open(&path, FixedClock::at(Timestamp::from_millis(0))).unwrap();
        let count = |conn: &Connection| -> rusqlite::Result<i64> {
            conn.query_row("SELECT count(*) FROM workspaces", [], |row| row.get(0))
        };

        let seen = db
            .read(|tx| {
                let before = count(tx)?;
                Connection::open(&path)
                    .unwrap()
                    .execute(
                        "INSERT INTO workspaces (id, name, created_at, last_opened_at)
                         VALUES (?1, 'outro', 0, 0)",
                        [trama_core::WorkspaceId::new().as_bytes()],
                    )
                    .unwrap();
                Ok((before, count(tx)?))
            })
            .unwrap();

        assert_eq!(seen, (0, 0));
        assert_eq!(count(&db.conn).unwrap(), 1);
    }

    #[test]
    fn a_failed_write_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trama.db");
        let mut db = Db::open(&path, FixedClock::at(Timestamp::from_millis(0))).unwrap();
        let before = db.info().unwrap();

        let result: Result<(), DbError> = db.write(|tx, _clock| {
            tx.execute("DELETE FROM database", [])?;
            Err(DbError::Pragma {
                pragma: "test",
                expected: "rollback",
                actual: "error".to_owned(),
            })
        });

        assert!(result.is_err());
        assert_eq!(db.info().unwrap(), before);
    }
}
