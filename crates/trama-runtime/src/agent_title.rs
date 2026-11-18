//! O título pertence à sessão e pode mudar sem um turno aberto (H19).

use tokio::sync::watch;
use tokio::task::JoinHandle;
use trama_acp::Session;
use trama_core::ThreadId;
use trama_core::external::{Patch, SessionBinding};

use crate::CancellationToken;
use crate::RuntimeError;
use crate::bridge::Bridge;

#[derive(Debug)]
pub struct TitleTask {
    task: JoinHandle<()>,
    cancel: CancellationToken,
}

impl TitleTask {
    pub fn watch(db: Bridge, thread: ThreadId, session: &Session) -> Self {
        let binding = session.binding();
        let mut titles = session.titles();
        let cancel = CancellationToken::new();
        let current = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                // Marca antes de gravar: uma mudança durante a escrita exige outra passagem.
                titles.borrow_and_update();
                if let Err(error) = persist(&db, thread, &binding, &titles, current.clone()).await {
                    tracing::warn!(%thread, %error, "failed to persist the ACP session title");
                }
                if titles.changed().await.is_err() {
                    break;
                }
            }
        });
        Self { task, cancel }
    }
}

impl Drop for TitleTask {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

/// Garante que o título já recebido está gravado antes de devolver o fim do turno.
pub async fn sync(db: &Bridge, thread: ThreadId, session: &Session) -> Result<(), RuntimeError> {
    persist(
        db,
        thread,
        &session.binding(),
        &session.titles(),
        CancellationToken::new(),
    )
    .await
}

async fn persist(
    db: &Bridge,
    thread: ThreadId,
    binding: &SessionBinding,
    titles: &watch::Receiver<Patch<String>>,
    cancel: CancellationToken,
) -> Result<(), RuntimeError> {
    let binding = binding.clone();
    let titles = titles.clone();
    db.write(thread, move |db, version| {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let current = db.session_binding(thread)?;
        if current.as_ref().is_none_or(|current| {
            current.session_id != binding.session_id || current.cwd != binding.cwd
        }) {
            return Ok(());
        }
        // Lê na execução da escrita: um consumidor atrasado nunca restaura um título antigo.
        let title = match &*titles.borrow() {
            Patch::Unchanged => return Ok(()),
            Patch::Cleared => None,
            Patch::Set(title) => Some(title.clone()),
        };
        if db.thread(thread)?.title != title {
            db.rename_thread(thread, title.as_deref(), version)?;
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
#[path = "agent_title_tests.rs"]
mod tests;
