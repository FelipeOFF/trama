//! A ponte com o banco: o `Db` não é `Sync`, então uma thread própria é a dona única da conexão
//! e roda, em ordem, as operações que o código async manda a ela.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use tokio::sync::oneshot;
use trama_core::{Clock, MutationVersion, Redactions, ThreadId};
use trama_db::{Db, DbError};

use crate::RuntimeError;

/// Uma operação que a thread do banco roda com a conexão.
type Job = Box<dyn FnOnce(&mut Db) + Send>;

/// Quantas vezes uma escrita é refeita quando outro processo grava na thread entre a leitura da
/// `mutation_version` e a escrita.
const CONFLICT_RETRIES: usize = 3;

/// O canal para a thread dona do banco. Quando o último clone sai, a thread fecha a conexão e
/// termina.
#[derive(Debug, Clone)]
pub struct Bridge {
    jobs: mpsc::Sender<Job>,
}

impl Bridge {
    /// Abre o banco em `path` numa thread própria e volta quando ele está aberto e migrado. O
    /// conteúdo que ele grava sai sem os valores de `redactions`.
    pub async fn open(
        path: PathBuf,
        clock: Arc<dyn Clock>,
        redactions: Redactions,
    ) -> Result<Self, RuntimeError> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (opened, open_result) = oneshot::channel();
        std::thread::Builder::new()
            .name("trama-db".to_owned())
            .spawn(move || {
                let mut db = match Db::open(&path, clock) {
                    Ok(mut db) => {
                        db.redact_with(redactions.clone());
                        let _ = opened.send(Ok(()));
                        db
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                for job in queue {
                    job(&mut db);
                    db.redact_with(redactions.clone());
                }
            })
            .map_err(RuntimeError::DbThread)?;
        open_result.await.map_err(|_| RuntimeError::Stopped)??;
        Ok(Self { jobs })
    }

    /// Roda `operation` na thread do banco e devolve o resultado.
    pub async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Db) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        Ok(self
            .enqueue(operation)?
            .await
            .map_err(|_| RuntimeError::Stopped)??)
    }

    /// Sends the operation now, even when its caller awaits the result later or drops it.
    pub fn enqueue<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Db) -> Result<T, DbError> + Send + 'static,
    ) -> Result<oneshot::Receiver<Result<T, DbError>>, RuntimeError> {
        let (reply, answer) = oneshot::channel();
        let redactions = crate::redaction::current();
        self.jobs
            .send(Box::new(move |db| {
                if let Some(redactions) = redactions {
                    db.redact_with(redactions);
                }
                let _ = reply.send(operation(db));
            }))
            .map_err(|_| RuntimeError::Stopped)?;
        Ok(answer)
    }

    /// Roda uma escrita na thread com a `mutation_version` atual dela. Se outro processo gravar
    /// na thread entre a leitura da versão e a escrita, a escrita é recusada sem gravar nada e
    /// refeita com a versão nova.
    pub async fn write<T: Send + 'static>(
        &self,
        thread: ThreadId,
        mut write: impl FnMut(&mut Db, MutationVersion) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        self.run(move |db| {
            let mut conflicts = 0;
            loop {
                let version = db.thread(thread)?.mutation_version;
                match write(db, version) {
                    Err(DbError::Conflict { .. }) if conflicts < CONFLICT_RETRIES => conflicts += 1,
                    result => return result,
                }
            }
        })
        .await
    }
}
