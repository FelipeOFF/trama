use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use trama_core::{Clock, ContentBlock, DatabaseId, DiffBase, Redactions, ThreadId, Timestamp};

use crate::DbError;
use crate::migrate::{self, SCHEMA_VERSION};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct NewThreadBaseSetting {
    path: PathBuf,
    load: fn(&Path) -> DiffBase,
}

/// O banco local do Trama: uma conexão `SQLite` configurada e migrada.
#[derive(Debug)]
pub struct Db {
    pub(crate) conn: Connection,
    clock: Box<dyn Clock>,
    /// Os segredos que o conteúdo gravado não pode trazer.
    pub(crate) redactions: Redactions,
    pub(crate) turn_version_files: RefCell<Option<crate::turn_versions::VersionFiles>>,
    new_thread_base: Option<NewThreadBaseSetting>,
}

/// Identidade e versão do banco local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseInfo {
    /// Id do banco, gerado quando o banco foi criado.
    pub id: DatabaseId,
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
            redactions: Redactions::new(),
            turn_version_files: RefCell::default(),
            new_thread_base: None,
        };
        db.write(|tx, clock| {
            tx.execute(
                "INSERT INTO database (singleton, id, created_at) VALUES (1, ?1, ?2)
                 ON CONFLICT (singleton) DO NOTHING",
                params![DatabaseId::new().as_bytes(), clock.now().as_millis()],
            )?;
            crate::usage::start_tracking(tx, clock.now())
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

    /// Redige com `redactions` o conteúdo que as escritas seguintes gravam (I51): os prompts, as
    /// mensagens dos turnos, a resposta que fecha o turno, os pedidos de enviar agora e as páginas
    /// das saídas longas de tool. O que já estava gravado fica como está.
    pub fn redact_with(&mut self, redactions: Redactions) {
        self.redactions = redactions;
    }

    /// Os blocos sem os segredos do conjunto de redação.
    pub(crate) fn redacted(&self, content: Vec<ContentBlock>) -> Vec<ContentBlock> {
        self.redactions.blocks(content)
    }

    /// O texto sem os segredos do conjunto de redação.
    pub(crate) fn redacted_text(&self, text: &str) -> String {
        self.redactions.text(text).into_owned()
    }

    /// Um valor JSON sem os segredos do conjunto de redação.
    pub(crate) fn redacted_value(&self, value: serde_json::Value) -> serde_json::Value {
        self.redactions.value(value)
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

    /// Supplies the instance setting to snapshot whenever a thread is created.
    pub fn configure_new_thread_base(&mut self, path: PathBuf, load: fn(&Path) -> DiffBase) {
        self.new_thread_base = Some(NewThreadBaseSetting { path, load });
    }

    /// Persists the initial base in the transaction that creates the thread. Operations that
    /// find an existing thread leave its base alone and return no new ID.
    pub(crate) fn write_new_thread<T>(
        &mut self,
        create: impl FnOnce(&Transaction<'_>, &dyn Clock) -> Result<(T, Option<ThreadId>), DbError>,
    ) -> Result<T, DbError> {
        let base = self
            .new_thread_base
            .as_ref()
            .map(|setting| (setting.load)(&setting.path));
        self.write(|tx, clock| {
            let (value, created) = create(tx, clock)?;
            if let (Some(thread), Some(base)) = (created, base) {
                crate::diff_bases::store_kind(tx, thread, &base)?;
            }
            Ok(value)
        })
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
#[path = "db_tests.rs"]
mod tests;
