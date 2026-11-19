//! As threads filhas dos subagentes do agente externo (H11).
//!
//! Cada subagente que um turno anuncia ganha uma thread filha, ligada à thread que o anunciou: a
//! do turno ou a de outro subagente. O que acontece na sessão dele vai para um turno da filha,
//! aberto quando ele começa a trabalhar e fechado quando ele fica ocioso, ou junto com o turno da
//! mãe, com o mesmo desfecho dela. Uma falha ao gravar uma filha, como a de um turno dela que outro
//! processo encerrou, fica no log e não para o turno da mãe.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::mpsc;
use trama_core::external::{ExternalEvent, Patch, SessionId, SessionState, SubagentPatch};
use trama_core::{ModelRef, StopReason, ThreadId, Turn, TurnState};
use trama_llm::CancellationToken;

use crate::lease::Lease;
use crate::reply::Reply;
use crate::runtime::Inner;
use crate::{RuntimeError, TurnEvent};

/// As threads filhas dos subagentes de um turno.
pub struct Children {
    inner: Arc<Inner>,
    /// A thread do turno.
    root: ThreadId,
    /// O modelo dos turnos das filhas: o do turno da mãe.
    model: ModelRef,
    events: mpsc::UnboundedSender<TurnEvent>,
    known: HashMap<SessionId, Child>,
}

/// A thread filha de um subagente e o turno aberto nela, se há um.
struct Child {
    thread: ThreadId,
    parent: ThreadId,
    title: Option<String>,
    turn: Option<ChildTurn>,
}

struct ChildTurn {
    reply: Reply,
    _lease: Lease,
}

impl Children {
    pub fn new(inner: Arc<Inner>, turn: &Turn, events: mpsc::UnboundedSender<TurnEvent>) -> Self {
        Self {
            inner,
            root: turn.thread_id,
            model: turn.model.clone(),
            events,
            known: HashMap::new(),
        }
    }

    /// Retoma as ligações já guardadas, inclusive de netas que voltam sem um novo anúncio.
    pub async fn restore(&mut self) -> Result<(), RuntimeError> {
        let root = self.root;
        self.known = self
            .inner
            .db
            .run(move |db| {
                let links = db.child_links(db.thread(root)?.workspace_id)?;
                let mut parents = vec![root];
                let mut known = HashMap::new();
                while let Some(parent) = parents.pop() {
                    for link in links.iter().filter(|link| link.parent_id == parent) {
                        let thread = db.thread(link.thread_id)?;
                        parents.push(thread.id);
                        known.insert(
                            link.session_id.clone(),
                            Child {
                                thread: thread.id,
                                parent,
                                title: thread.title,
                                turn: None,
                            },
                        );
                    }
                }
                Ok(known)
            })
            .await?;
        Ok(())
    }

    /// Um evento do turno: um subagente que ele anuncia ganha a thread filha.
    pub async fn parent_event(&mut self, event: &ExternalEvent) {
        if let ExternalEvent::Subagent(patch) = event {
            let announced = self.announce(self.root, patch).await;
            unrecorded(&patch.session_id, announced);
        }
    }

    /// Um evento da sessão de um subagente: entra no turno da thread filha dele, aberto agora se
    /// ela não tem um. Um subagente que ele anuncia ganha a filha dele, abaixo da dele.
    pub async fn child_event(&mut self, session: SessionId, event: ExternalEvent) {
        let recorded = self.record(&session, event).await;
        unrecorded(&session, recorded);
    }

    /// Grava o que chegou aos turnos abertos das filhas desde a última gravação. Um turno que não
    /// aceita mais a gravação sai de cena, e o trabalho seguinte do subagente abre outro.
    pub async fn flush(&mut self) {
        for (session, child) in &mut self.known {
            let Some(turn) = child.turn.as_mut() else {
                continue;
            };
            if let Err(error) = turn.reply.flush().await {
                unrecorded(session, Err(error));
                child.turn = None;
            }
        }
    }

    /// Fecha os turnos abertos das filhas com o estado final do turno da mãe.
    pub async fn close(&mut self, state: &TurnState) {
        for (session, child) in &mut self.known {
            if let Some(turn) = child.turn.take() {
                let closed = turn
                    .reply
                    .close(turn.reply.content().to_vec(), state.clone())
                    .await;
                unrecorded(session, closed.map(drop));
            }
        }
    }

    async fn record(
        &mut self,
        session: &SessionId,
        event: ExternalEvent,
    ) -> Result<(), RuntimeError> {
        let thread = self.child(self.root, session).await?;
        self.open(session).await?;
        if let ExternalEvent::Subagent(patch) = &event {
            self.announce(thread, patch).await?;
        }
        if let Some(turn) = self.turn(session) {
            turn.apply(event.clone());
        }
        let _ = self.events.send(TurnEvent::Child { thread, event });
        Ok(())
    }

    /// Aplica o patch do subagente à filha dele, criada abaixo de `parent` se ainda não existe: o
    /// título vira o da thread, e o estado abre ou fecha o turno dela.
    async fn announce(
        &mut self,
        parent: ThreadId,
        patch: &SubagentPatch,
    ) -> Result<(), RuntimeError> {
        let session = &patch.session_id;
        self.child(parent, session).await?;
        if let Patch::Set(title) = &patch.title {
            self.rename(session, title).await?;
        }
        match patch.state {
            Patch::Set(SessionState::Running | SessionState::RequiresAction) => {
                self.open(session).await
            }
            Patch::Set(SessionState::Idle) => self.finish(session).await,
            _ => Ok(()),
        }
    }

    /// A thread filha do subagente: a que o turno já conhece, senão a guardada abaixo de `parent`,
    /// senão uma nova.
    async fn child(
        &mut self,
        parent: ThreadId,
        session: &SessionId,
    ) -> Result<ThreadId, RuntimeError> {
        if let Some(child) = self.known.get(session) {
            return Ok(child.thread);
        }
        let key = session.clone();
        let thread = self
            .inner
            .db
            .write(parent, move |db, version| {
                db.child_thread(parent, &key, version)
            })
            .await?;
        self.known.insert(
            session.clone(),
            Child {
                thread: thread.id,
                parent,
                title: thread.title,
                turn: None,
            },
        );
        Ok(thread.id)
    }

    /// Abre o turno da filha, se ela não tem um aberto, e avisa quem lê o turno da mãe.
    async fn open(&mut self, session: &SessionId) -> Result<(), RuntimeError> {
        let Some(child) = self.known.get_mut(session) else {
            return Ok(());
        };
        if child.turn.is_some() {
            return Ok(());
        }
        let (thread, model) = (child.thread, self.model.clone());
        let turn = self
            .inner
            .db
            .write(thread, move |db, version| {
                db.start_child_turn(thread, &model, version)
            })
            .await?;
        let lease = Lease::hold(&self.inner, turn.id, CancellationToken::new()).await?;
        child.turn = Some(ChildTurn {
            reply: Reply::new(self.inner.db.clone(), &turn),
            _lease: lease,
        });
        let _ = self.events.send(TurnEvent::ChildStarted {
            thread,
            parent: child.parent,
            title: child.title.clone(),
        });
        Ok(())
    }

    /// Fecha o turno da filha de um subagente que ficou ocioso: ele terminou o que fazia.
    async fn finish(&mut self, session: &SessionId) -> Result<(), RuntimeError> {
        let Some(turn) = self
            .known
            .get_mut(session)
            .and_then(|child| child.turn.take())
        else {
            return Ok(());
        };
        let state = TurnState::Completed {
            stop: StopReason::EndTurn,
        };
        turn.reply
            .close(turn.reply.content().to_vec(), state)
            .await?;
        Ok(())
    }

    /// Dá à filha o título do subagente, se ele mudou.
    async fn rename(&mut self, session: &SessionId, title: &str) -> Result<(), RuntimeError> {
        let Some(child) = self.known.get_mut(session) else {
            return Ok(());
        };
        if child.title.as_deref() == Some(title) {
            return Ok(());
        }
        let (thread, name) = (child.thread, title.to_owned());
        let renamed = self
            .inner
            .db
            .write(thread, move |db, version| {
                db.rename_thread(thread, Some(&name), version)
            })
            .await?;
        child.title = renamed.title;
        Ok(())
    }

    fn turn(&mut self, session: &SessionId) -> Option<&mut Reply> {
        self.known
            .get_mut(session)?
            .turn
            .as_mut()
            .map(|turn| &mut turn.reply)
    }
}

/// Deixa no log a falha ao gravar o trabalho de um subagente.
fn unrecorded(session: &SessionId, result: Result<(), RuntimeError>) {
    if let Err(error) = result {
        tracing::warn!("could not record the work of subagent {session}: {error}");
    }
}
