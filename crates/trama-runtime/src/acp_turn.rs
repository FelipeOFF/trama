//! O turno do agente externo (H02): o agente roda o turno inteiro na sessão da thread, sem as
//! rodadas do turno de provider.
//!
//! O runtime abre ou retoma a sessão da thread (G07), aplica o modelo dela (G10), manda o prompt
//! com o handoff do que a sessão ainda não viu e grava o conteúdo externo aos lotes enquanto ele
//! chega (G03, H20). O fim do agente vira o estado do turno, sem uso de tokens (G08, G15). Depois,
//! o checkout é sincronizado com a árvore, porque o agente grava direto no disco (G04).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use trama_acp::{
    Agent, ConfigSetting, Failure, Outcome, Prompt, PromptRefusal, Replies, Session, SessionSetup,
    TurnEnd, TurnStream,
};
use trama_core::external::{self, ConfigValue, ExternalEvent, SessionBinding};
use trama_core::{
    CheckoutId, ContentBlock, FailureCategory, Message, MessageId, Role, ThreadId, Turn, TurnId,
    TurnState,
};
use trama_db::{Db, DbError, Transcript, TurnReply};
use trama_llm::CancellationToken;

use crate::bridge::Bridge;
use crate::claude_agent::{self, model_option};
use crate::runtime::Inner;
use crate::{
    ElicitationPrompt, PermissionPrompt, RuntimeError, TurnEvent, TurnHandle, TurnOutcome,
};

/// Começa a executar o turno do agente numa task própria. Sem o agente, como quando ele não
/// subiu, o turno termina com a falha.
pub fn spawn(inner: Arc<Inner>, turn: Turn, agent: Result<Agent, Failure>) -> TurnHandle {
    let (events, receiver) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let (thread, id) = (turn.thread_id, turn.id);
    let reply = Reply::new(inner.db.clone(), &turn);
    let task = tokio::spawn(
        AcpTurn {
            inner,
            turn,
            cancel: cancel.clone(),
            events,
            reply,
        }
        .run(agent),
    );
    TurnHandle::new(thread, id, receiver, cancel, task)
}

/// Onde a thread trabalha e a sessão que ela guardou.
struct Place {
    checkout_id: CheckoutId,
    checkout_root: PathBuf,
    setup: SessionSetup,
    binding: Option<SessionBinding>,
}

/// O turno em execução.
struct AcpTurn {
    inner: Arc<Inner>,
    turn: Turn,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
    reply: Reply,
}

impl AcpTurn {
    async fn run(mut self, agent: Result<Agent, Failure>) -> Result<TurnOutcome, RuntimeError> {
        let agent = match agent {
            Ok(agent) => agent,
            Err(failure) => return self.finish(Outcome::Failed(failure)).await,
        };
        let thread = self.turn.thread_id;
        let (transcript, place) = self.start().await?;
        let opened = self
            .cancel
            .run_until_cancelled(self.session(&agent, &place))
            .await;
        let session = match opened {
            Some(Ok(session)) => session,
            Some(Err(failure)) => return self.finish(Outcome::Failed(failure)).await,
            None => return self.finish(Outcome::Cancelled).await,
        };
        let saved = self.bind(place.binding.as_ref(), &session).await?;
        let configured = self
            .cancel
            .run_until_cancelled(apply_model(&session, &self.turn.model.model_id))
            .await;
        match configured {
            Some(Ok(())) => {}
            Some(Err(failure)) => {
                self.inner.claude_agent.keep_session(thread, session);
                return self.finish(Outcome::Failed(failure)).await;
            }
            None => return self.finish(Outcome::Cancelled).await,
        }
        let prompted = self
            .cancel
            .run_until_cancelled(self.prompt(&agent, &place.setup, session, &transcript))
            .await;
        let Some((session, stream)) = prompted else {
            return self.finish(Outcome::Cancelled).await;
        };
        self.follow_session(session, saved, stream, place.checkout_id)
            .await
    }

    async fn follow_session(
        &mut self,
        session: Session,
        saved: SessionBinding,
        stream: Result<TurnStream, Failure>,
        checkout: CheckoutId,
    ) -> Result<TurnOutcome, RuntimeError> {
        let end = match stream {
            Ok(stream) => self.follow(stream).await,
            Err(failure) => Ok(failed_end(failure, Vec::new())),
        };
        let closed = async {
            let end = end?;
            self.bind(Some(&saved), &session).await?;
            self.inner
                .claude_agent
                .keep_session(self.turn.thread_id, session);
            self.reply.close(end).await
        }
        .await;
        self.sync(checkout).await;
        Ok(TurnOutcome { turn: closed? })
    }

    async fn start(&self) -> Result<(Transcript, Place), RuntimeError> {
        let (thread, id) = (self.turn.thread_id, self.turn.id);
        let home = self.inner.home.clone();
        self.inner
            .db
            .write(thread, move |db, version| {
                db.advance_turn(id, TurnState::Streaming, None, version)?;
                Ok((
                    db.load_transcript(thread)?,
                    place(db, thread, home.as_deref())?,
                ))
            })
            .await
    }

    /// Fecha o turno antes de o agente receber o prompt.
    async fn finish(self, outcome: Outcome) -> Result<TurnOutcome, RuntimeError> {
        let closed = self
            .reply
            .close(TurnEnd {
                outcome,
                content: Vec::new(),
            })
            .await?;
        Ok(TurnOutcome { turn: closed })
    }

    /// A sessão da thread: a que o runtime guarda aberta, senão a guardada no banco, retomada
    /// sem replay, senão uma nova (G07).
    async fn session(&self, agent: &Agent, place: &Place) -> Result<Session, Failure> {
        if let Some(session) = self.inner.claude_agent.take_session(self.turn.thread_id)
            && session.binding().cwd == place.checkout_root
            && place
                .binding
                .as_ref()
                .is_none_or(|binding| *binding == session.binding())
        {
            return Ok(session);
        }
        let opened = match &place.binding {
            Some(binding) => agent.resume_session(&place.setup, binding).await,
            None => agent.open_session(&place.setup).await,
        };
        opened.map_err(|error| claude_agent::failure(&error))
    }

    /// Guarda o vínculo da sessão, se ele mudou desde `saved`, e devolve o vínculo gravado.
    async fn bind(
        &self,
        saved: Option<&SessionBinding>,
        session: &Session,
    ) -> Result<SessionBinding, RuntimeError> {
        let binding = session.binding();
        if saved == Some(&binding) {
            return Ok(binding);
        }
        let thread = self.turn.thread_id;
        self.inner
            .db
            .write(thread, move |db, version| {
                db.bind_session(thread, &binding, version)
            })
            .await
    }

    /// Manda o prompt do turno, com o transcript que a sessão ainda não viu antes dele. Uma sessão
    /// cujo processo acabou é retomada no processo novo do agente antes do envio (G06).
    async fn prompt(
        &self,
        agent: &Agent,
        setup: &SessionSetup,
        session: Session,
        transcript: &Transcript,
    ) -> (Session, Result<TurnStream, Failure>) {
        let (earlier, text) = split(transcript, self.turn.id);
        let prompt = || Prompt::new(text.clone()).in_turn(self.turn.id, &earlier);
        match session.prompt(prompt(), self.cancel.clone()) {
            Ok(stream) => return (session, Ok(stream)),
            Err(PromptRefusal::Ended) => {}
            Err(refusal) => return (session, Err(refused(refusal))),
        }
        let resumed = match agent.resume_session(setup, &session.binding()).await {
            Ok(session) => session,
            Err(error) => return (session, Err(claude_agent::failure(&error))),
        };
        let stream = match apply_model(&resumed, &self.turn.model.model_id).await {
            Ok(()) => resumed
                .prompt(prompt(), self.cancel.clone())
                .map_err(refused),
            Err(failure) => Err(failure),
        };
        (resumed, stream)
    }

    /// Lê o turno do agente até o fim: repassa cada evento a quem lê o turno e grava o conteúdo
    /// externo a cada intervalo.
    async fn follow(&mut self, mut stream: TurnStream) -> Result<TurnEnd, RuntimeError> {
        let result = self.read(&mut stream).await;
        if result.is_err() {
            self.cancel.cancel();
            while let Some(event) = stream.next().await {
                if matches!(event, trama_acp::TurnEvent::End(_)) {
                    break;
                }
            }
        }
        result
    }

    async fn read(&mut self, stream: &mut TurnStream) -> Result<TurnEnd, RuntimeError> {
        let replies = stream.replies();
        let mut batch = tokio::time::interval(self.inner.flush_interval);
        batch.set_missed_tick_behavior(MissedTickBehavior::Delay);
        batch.reset();
        loop {
            tokio::select! {
                event = stream.next() => match event {
                    Some(trama_acp::TurnEvent::End(end)) => return Ok(end),
                    Some(event) => self.receive(event, &replies).await?,
                    None => return Ok(lost_end(std::mem::take(&mut self.reply.content))),
                },
                _ = batch.tick() => self.reply.flush().await?,
            }
        }
    }

    async fn receive(
        &mut self,
        event: trama_acp::TurnEvent,
        replies: &Replies,
    ) -> Result<(), RuntimeError> {
        use trama_acp::TurnEvent as Acp;
        let event = match event {
            Acp::External(event) => {
                if let ExternalEvent::Title(title) = &event {
                    self.rename(title.clone()).await?;
                }
                self.reply.apply(event.clone());
                TurnEvent::External(event)
            }
            Acp::Permission(request) => {
                TurnEvent::Permission(PermissionPrompt::new(request, replies.clone()))
            }
            Acp::Elicitation(request) => {
                TurnEvent::Elicitation(ElicitationPrompt::new(request, replies.clone()))
            }
            Acp::ElicitationComplete { elicitation_id } => {
                TurnEvent::ElicitationComplete { elicitation_id }
            }
            Acp::Withdrawn(id) => TurnEvent::Withdrawn(id),
            // Os subagentes ainda não têm thread filha.
            Acp::Child { .. } | Acp::End(_) => return Ok(()),
        };
        // Quem consome pode ter parado de ler; o turno segue, e um pedido sem leitor vai ao agente
        // como `cancelled`.
        let _ = self.events.send(event);
        Ok(())
    }

    /// Dá à thread o título que o agente mandou (H19).
    async fn rename(&self, title: Option<String>) -> Result<(), RuntimeError> {
        let thread = self.turn.thread_id;
        self.inner
            .db
            .write(thread, move |db, version| {
                db.rename_thread(thread, title.as_deref(), version)
            })
            .await?;
        Ok(())
    }

    /// Leva as mudanças que o agente fez no disco à linha do tempo montada (G04).
    async fn sync(&self, checkout: CheckoutId) {
        let event = match self
            .inner
            .db
            .run(move |db| db.sync_checkout(checkout))
            .await
        {
            Ok(synced) => TurnEvent::Synced {
                warnings: synced.warnings,
            },
            Err(error) => TurnEvent::SyncFailed {
                message: error.to_string(),
            },
        };
        let _ = self.events.send(event);
    }
}

/// O checkout e o workspace da thread e a sessão guardada dela.
fn place(db: &Db, thread: ThreadId, home: Option<&Path>) -> Result<Place, DbError> {
    let record = db.thread(thread)?;
    let checkout = db.checkout(record.checkout_id)?;
    let workspace = db
        .workspace_root(record.workspace_id)?
        .unwrap_or_else(|| checkout.root.clone());
    let mut setup = SessionSetup::new(thread, &checkout.root).workspace(workspace);
    if let Some(home) = home {
        setup = setup.home(home);
    }
    Ok(Place {
        checkout_id: checkout.id,
        checkout_root: checkout.root,
        setup,
        binding: db.session_binding(thread)?,
    })
}

/// Aplica o modelo da thread na config option de modelo da sessão, quando ele não é o atual
/// (G10). Uma sessão sem opção de modelo fica no modelo do agente.
async fn apply_model(session: &Session, model: &str) -> Result<(), Failure> {
    let Some(option) = model_option(&session.config_options()).cloned() else {
        return Ok(());
    };
    if let ConfigValue::Select { current_value, .. } = &option.value
        && current_value == model
    {
        return Ok(());
    }
    session
        .set_config(&option.config_id, ConfigSetting::Select(model.to_owned()))
        .await
        .map_err(|error| match error {
            trama_acp::Error::UnknownConfigOption { .. }
            | trama_acp::Error::UnlistedConfigValue { .. } => {
                Failure::new(FailureCategory::NotFound, error.to_string())
            }
            _ => claude_agent::failure(&error),
        })
}

/// O transcript antes do turno e o texto do turno: as mensagens da pessoa nele, em ordem.
fn split(transcript: &Transcript, turn: TurnId) -> (Vec<Message>, String) {
    let mut earlier = Vec::new();
    let mut text = Vec::new();
    for record in &transcript.turns {
        if record.turn.id != turn {
            earlier.extend(record.messages.iter().cloned());
            continue;
        }
        for message in record.messages.iter().filter(|m| m.role == Role::User) {
            text.extend(message.content.iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.clone()),
                _ => None,
            }));
        }
    }
    (earlier, text.join("\n\n"))
}

/// A falha do turno quando o agente recusa o prompt sem enviá-lo.
fn refused(refusal: PromptRefusal) -> Failure {
    Failure::new(FailureCategory::Conflict, refusal.to_string())
}

const fn failed_end(failure: Failure, content: Vec<ContentBlock>) -> TurnEnd {
    TurnEnd {
        outcome: Outcome::Failed(failure),
        content,
    }
}

/// O fim de um turno cujo stream acabou sem o fim, mantendo o parcial.
fn lost_end(content: Vec<ContentBlock>) -> TurnEnd {
    failed_end(
        Failure::new(
            FailureCategory::Internal,
            "o turno do agente parou sem o fim",
        ),
        content,
    )
}

/// O estado final do turno para o fim do agente (G08, G15). O limite de uso não leva a `waiting`.
fn final_state(outcome: Outcome) -> TurnState {
    match outcome {
        Outcome::Completed { stop } => TurnState::Completed { stop },
        Outcome::Cancelled => TurnState::Cancelled,
        Outcome::Failed(failure) => TurnState::Failed {
            category: failure.category,
            message: failure.message,
            resume_at: None,
        },
    }
}

/// O conteúdo externo do turno enquanto ele chega, gravado numa mensagem do assistente criada na
/// primeira gravação e atualizada no lugar depois.
struct Reply {
    db: Bridge,
    thread: ThreadId,
    turn: TurnId,
    content: Vec<ContentBlock>,
    changed: bool,
    saved: Option<MessageId>,
}

impl Reply {
    const fn new(db: Bridge, turn: &Turn) -> Self {
        Self {
            db,
            thread: turn.thread_id,
            turn: turn.id,
            content: Vec::new(),
            changed: false,
            saved: None,
        }
    }

    fn apply(&mut self, event: ExternalEvent) {
        external::apply(&mut self.content, event);
        self.changed = true;
    }

    /// Grava o conteúdo, se ele mudou desde a última gravação.
    async fn flush(&mut self) -> Result<(), RuntimeError> {
        if !std::mem::take(&mut self.changed) || self.content.is_empty() {
            return Ok(());
        }
        let content = self.content.clone();
        if let Some(message) = self.saved {
            self.db
                .write(self.thread, move |db, version| {
                    db.update_message(message, content.clone(), version)
                })
                .await?;
        } else {
            let turn = self.turn;
            let message = self
                .db
                .write(self.thread, move |db, version| {
                    db.append_message(turn, Role::Assistant, content.clone(), version)
                })
                .await?;
            self.saved = Some(message.id);
        }
        Ok(())
    }

    /// Fecha o turno com o fim do agente: o conteúdo final e o estado numa transação só, sem uso
    /// de tokens, que o agente não informa.
    async fn close(&self, end: TurnEnd) -> Result<Turn, RuntimeError> {
        let reply = match self.saved {
            Some(message) => TurnReply::Replace {
                message,
                content: end.content,
            },
            None => TurnReply::Append(end.content),
        };
        let state = final_state(end.outcome);
        let turn = self.turn;
        self.db
            .write(self.thread, move |db, version| {
                db.close_turn(turn, Some(reply.clone()), state.clone(), None, version)
            })
            .await
    }
}
