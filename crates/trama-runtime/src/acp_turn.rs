//! O turno do agente externo (H02, H35): o Claude Agent ou um agente declarado nas settings roda
//! o turno inteiro na sessão da thread, sem as rodadas do turno de provider.
//!
//! O runtime abre ou retoma a sessão da thread (G07), aplica o modelo dela (G10), manda o prompt
//! com o handoff do que a sessão ainda não viu e grava o conteúdo externo aos lotes enquanto ele
//! chega (G03, H20). O fim do agente vira o estado do turno, sem uso de tokens (G08, G15). Depois,
//! o checkout é sincronizado com a árvore, porque o agente grava direto no disco (G04).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use trama_acp::{
    Agent, ConfigSetting, Failure, Outcome, Prompt, PromptRefusal, Replies, Session, SessionSetup,
    TurnEnd, TurnStream,
};
use trama_core::external::{
    ConfigValue, ExternalEvent, Patch, SessionBinding, SessionId, SessionState,
};
use trama_core::{
    AgentUsage, CheckoutId, ContentBlock, FailureCategory, Message, ModelRef, Role, ThreadId, Turn,
    TurnId, TurnState,
};
use trama_db::{AgentOptionValue, Db, DbError, Transcript};
use trama_llm::CancellationToken;

use crate::agents::{self, Kind};
use crate::children::{Children, StopRequest};
use crate::claude_agent::{model_option, offers};
use crate::external_redaction::ExternalRedaction;
use crate::lease;
use crate::machine::MachineNotices;
use crate::owner;
use crate::references;
use crate::reply::Reply;
use crate::runtime::{Inner, Runtime};
use crate::usage;
use crate::{ElicitationPrompt, PermissionPrompt, RuntimeError, TurnEvent, TurnOutcome};
use crate::{agent_overlay, claude_overlay};

/// Executa o turno do agente. Sem o agente, como quando ele não subiu, o turno termina com a
/// falha.
pub async fn run(
    runtime: Runtime,
    turn: Turn,
    agent: Result<Agent, Failure>,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    let inner = Arc::clone(&runtime.inner);
    let reply = Reply::new(inner.db.clone(), &turn);
    let children = Children::new(runtime.clone(), &turn, events.clone());
    let redaction = ExternalRedaction::new(inner.redactions());
    Box::pin(
        AcpTurn {
            runtime,
            inner,
            turn,
            cancel,
            events,
            reply,
            children,
            redaction,
            child_redactions: HashMap::new(),
            reported: None,
            machine: None,
        }
        .run(agent),
    )
    .await
}

/// Onde a thread trabalha e a sessão que ela guardou.
struct Place {
    checkout_id: CheckoutId,
    /// A pasta da sessão: a do checkout ou, num workspace virtual, a do membro principal (K34).
    checkout_root: PathBuf,
    /// Os outros membros do workspace virtual, que vão como `additional_directories`. The
    /// projects attached to the thread (#150) go there too.
    additional: Vec<PathBuf>,
    path_notice: String,
    setup: SessionSetup,
    binding: Option<SessionBinding>,
}

/// O que o turno leu antes de abrir a sessão.
struct Prepared {
    transcript: Transcript,
    place: Place,
    environments: crate::environments::TurnEnvironments,
    /// Os servidores MCP que ficaram fora da sobreposição.
    left_out: Vec<String>,
    /// Se a sessão precisa do `trama-env`: o turno cita um ambiente remoto, e ele vai à sessão.
    wants_server: bool,
}

/// O turno em execução.
struct AcpTurn {
    runtime: Runtime,
    inner: Arc<Inner>,
    turn: Turn,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
    reply: Reply,
    /// As threads filhas dos subagentes que o turno anuncia (H11).
    children: Children,
    /// O redator do conteúdo externo, antes do evento ao consumidor e da resposta gravada.
    redaction: ExternalRedaction,
    /// O redator do conteúdo de cada sessão de subagente, aberto enquanto ela trabalha: um
    /// segredo partido entre duas notificações da sessão sai como um marcador só.
    child_redactions: HashMap<SessionId, ExternalRedaction>,
    /// O uso que o agente informou no turno (J25).
    reported: Option<AgentUsage>,
    /// Os avisos do monitor da máquina para o turno, depois que ele se registra.
    machine: Option<Arc<MachineNotices>>,
}

impl AcpTurn {
    async fn run(mut self, agent: Result<Agent, Failure>) -> Result<TurnOutcome, RuntimeError> {
        let inner = Arc::clone(&self.inner);
        let outcome = lease::run(
            &inner,
            self.turn.id,
            self.cancel.clone(),
            Box::pin(self.execute(agent)),
        )
        .await;
        if let Ok(outcome) = &outcome {
            self.children.close(&outcome.turn.state).await;
        }
        outcome
    }

    async fn execute(
        &mut self,
        agent: Result<Agent, Failure>,
    ) -> Result<TurnOutcome, RuntimeError> {
        crate::turn_versions::sync_turn(
            &self.inner,
            &self.turn,
            trama_db::TurnMoment::Start,
            &self.events,
        )
        .await;
        let agent = match agent {
            Ok(agent) => agent,
            Err(failure) => return self.finish(Outcome::Failed(failure)).await,
        };
        let Prepared {
            transcript,
            place,
            environments,
            left_out,
            wants_server,
        } = self.prepare(&agent).await?;
        // Num turno ACP, o Trama não monta os resultados das tools do agente: só a pessoa é
        // avisada do uso da máquina (K28).
        let machine = crate::machine::watch(
            &self.inner,
            self.turn.id,
            std::iter::once(place.checkout_root.clone())
                .chain(place.additional.iter().cloned())
                .collect(),
            self.events.clone(),
            false,
        )
        .await;
        self.machine = Some(machine.notices());
        let session = match self.open(&agent, &place, wants_server).await? {
            Ok(session) => session,
            Err(closed) => return Ok(closed),
        };
        self.servers_left_out(left_out, &session);
        self.bind(&session).await?;
        self.watch_title(&session);
        let session = match self.configure(&agent, session).await? {
            Ok(session) => session,
            Err(closed) => return Ok(closed),
        };
        self.prompt_and_follow(&agent, &place, session, &transcript, &environments)
            .await
    }

    /// O que o turno lê antes de abrir a sessão: a fila, o transcript, o lugar da thread com a
    /// sobreposição, os ambientes do turno e as threads filhas.
    async fn prepare(&mut self, agent: &Agent) -> Result<Prepared, RuntimeError> {
        owner::read_queue(&self.inner, &self.turn, &self.events).await?;
        let (transcript, mut place) = self.start().await?;
        let environments = self.runtime.turn_environments(&self.turn).await?;
        let (left_out, server) = self.overlay(agent, &mut place).await?;
        self.children.restore().await?;
        // Um turno que cita um ambiente remoto quer o `trama-env` na sessão (J37).
        let wants_server = server && environments.remotes().next().is_some();
        Ok(Prepared {
            transcript,
            place,
            environments,
            left_out,
            wants_server,
        })
    }

    /// Manda o prompt do turno, com o que ele leva sobre os ambientes citados (J37) e o bloco das
    /// outras threads do checkout quando ele muda (#127), e segue o turno do agente até o fim. O
    /// `ssh_config` do turno vive até o fim do turno, inclusive na falha e no cancelamento.
    async fn prompt_and_follow(
        &mut self,
        agent: &Agent,
        place: &Place,
        session: Session,
        transcript: &Transcript,
        environments: &crate::environments::TurnEnvironments,
    ) -> Result<TurnOutcome, RuntimeError> {
        let carried = session
            .mcp_servers()
            .iter()
            .any(|name| name == crate::environments::SERVER_NAME);
        let reached =
            crate::environments::acp_prompt(&self.inner, &self.turn, environments, carried).await?;
        let path = crate::checkout_path::opened(&self.inner, &self.turn, place.path_notice.clone())
            .await?;
        let checkout =
            crate::checkout_threads::acp_opened(&self.inner, &self.turn, &self.events).await?;
        let isolated = crate::isolation::opened(&self.inner, &self.turn).await?;
        let edits = crate::external_edits::acp_opened(&self.inner, &self.turn).await?;
        let appended: Vec<&str> = reached
            .text
            .as_deref()
            .into_iter()
            .chain(path.as_deref())
            .chain(checkout.as_deref())
            .chain(isolated.as_deref())
            .chain(edits.as_deref())
            .collect();
        let appended = (!appended.is_empty()).then(|| appended.join("\n\n"));
        let prompted = self
            .cancel
            .run_until_cancelled(self.prompt(
                agent,
                place,
                session,
                transcript,
                appended.as_deref(),
            ))
            .await;
        let Some((session, stream)) = prompted else {
            return self.finish(Outcome::Cancelled).await;
        };
        if stream.is_ok() {
            self.inner.agents.keep_session(
                self.turn.thread_id,
                self.provider(),
                agent,
                session.clone(),
            );
        }
        let outcome = self.follow_session(agent, session, stream).await;
        drop(reached);
        outcome
    }

    /// A sessão do turno, ou o turno fechado quando ela não abre ou o turno é cancelado antes.
    async fn open(
        &self,
        agent: &Agent,
        place: &Place,
        wants_server: bool,
    ) -> Result<Result<Session, TurnOutcome>, RuntimeError> {
        let opened = self
            .cancel
            .run_until_cancelled(self.session(agent, place, wants_server))
            .await;
        Ok(match opened {
            Some(Ok(session)) => Ok(session),
            Some(Err(failure)) => Err(self.finish(Outcome::Failed(failure)).await?),
            None => Err(self.finish(Outcome::Cancelled).await?),
        })
    }

    /// Aplica o modelo da thread na sessão (G10); uma falha ou o cancelamento fecham o turno, com
    /// a sessão guardada para o próximo.
    async fn configure(
        &self,
        agent: &Agent,
        session: Session,
    ) -> Result<Result<Session, TurnOutcome>, RuntimeError> {
        let thread = self.turn.thread_id;
        let chosen = self.chosen_options().await?;
        let configured = self
            .cancel
            .run_until_cancelled(async {
                apply_model(&session, &self.turn.model).await?;
                apply_options(&session, &chosen).await;
                Ok(())
            })
            .await;
        crate::agent_title::sync(&self.inner, thread, &session).await?;
        Ok(match configured {
            Some(Ok(())) => Ok(session),
            Some(Err(failure)) => {
                self.inner
                    .agents
                    .keep_session(thread, self.provider(), agent, session);
                Err(self.finish(Outcome::Failed(failure)).await?)
            }
            None => Err(self.finish(Outcome::Cancelled).await?),
        })
    }

    async fn follow_session(
        &mut self,
        agent: &Agent,
        session: Session,
        stream: Result<TurnStream, Failure>,
    ) -> Result<TurnOutcome, RuntimeError> {
        self.watch_title(&session);
        let prompted = stream.is_ok();
        let end = match stream {
            Ok(stream) => {
                let mut stops = self.children.listen_for_stops();
                self.follow(stream, &session, &mut stops).await
            }
            Err(failure) => Ok(failed_end(failure, Vec::new())),
        }
        .inspect_err(|_| {
            self.inner.agents.forget_session(self.turn.thread_id);
        });
        let closed = async {
            let end = end?;
            let aborted =
                self.cancel.is_cancelled() || !matches!(end.outcome, Outcome::Completed { .. });
            for event in self.redaction.finish(aborted) {
                self.external(event).await;
            }
            // As sessões de subagentes ainda abertas fecham com o turno: o que cada redator
            // segurava sai antes de os turnos das filhas fecharem.
            let child_redactions = std::mem::take(&mut self.child_redactions);
            for (session, mut redaction) in child_redactions {
                for event in redaction.finish(aborted) {
                    self.children.child_event(session.clone(), event).await;
                }
            }
            let binding = self.bind(&session).await?;
            crate::agent_title::sync(&self.inner, self.turn.thread_id, &session).await?;
            self.inner
                .agents
                .keep_session(self.turn.thread_id, self.provider(), agent, session);
            // O agente que recebeu o prompt e não informou nada fica marcado como sem uso.
            if prompted {
                let reported = self.reported.take().unwrap_or_default();
                usage::record_agent_turn(
                    &self.inner,
                    &self.turn,
                    binding.session_id.to_string(),
                    reported,
                )
                .await?;
            }
            let state = if self.cancel.is_cancelled() {
                TurnState::Cancelled
            } else {
                final_state(end.outcome)
            };
            self.record_machine().await?;
            self.sync(true).await;
            // A resposta gravada é a que o turno mostrou, já redigida, e não a crua do agente.
            self.reply.close(self.reply.content().to_vec(), state).await
        }
        .await;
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

    /// Põe na sessão do agente o que o Trama sobrepõe a ele (I48, I49, I58, I60 a I63) e avisa
    /// das settings e dos hooks que ficaram de fora. Num workspace com ambientes configurados, a
    /// sessão leva também o `trama-env`, quando o agente anuncia o MCP stdio (J37). Devolve os
    /// servidores MCP que ficaram de fora e se o `trama-env` vai.
    async fn overlay(
        &self,
        agent: &Agent,
        place: &mut Place,
    ) -> Result<(Vec<String>, bool), RuntimeError> {
        let thread = self.turn.thread_id;
        let overlay = match self.inner.agents.kind(self.provider(), agent).await {
            Kind::ClaudeAgent => claude_overlay::prepare(&self.inner, thread).await?,
            kind => agent_overlay::prepare(&self.inner, thread, &kind).await?,
        };
        if !overlay.rejected.is_empty() {
            let _ = self.events.send(TurnEvent::SettingsRejected {
                problems: overlay.rejected,
            });
        }
        if !overlay.hooks_left_out.is_empty() {
            let _ = self.events.send(TurnEvent::HooksLeftOut {
                problems: overlay.hooks_left_out,
            });
        }
        for warning in overlay.withheld {
            tracing::warn!("a vault secret stayed out of an http hook of the Claude Agent");
            let _ = self.events.send(TurnEvent::SecretWithheld { warning });
        }
        let mut servers = overlay.servers;
        let (_, settings) = agent_overlay::thread_settings(&self.inner, thread).await?;
        let server =
            !crate::environments::declared(&settings).is_empty() && agent.announces_mcp_stdio();
        if server {
            servers.push(self.inner.remotes.server(&self.inner.instance, thread));
        }
        place.setup = std::mem::replace(
            &mut place.setup,
            SessionSetup::new(thread, &place.checkout_root),
        )
        .additional_directories(place.additional.clone())
        .mcp_servers(servers)
        .claude(overlay.claude)
        .gemini(overlay.gemini);
        Ok((overlay.left_out, server))
    }

    /// Avisa, uma vez no turno, dos servidores MCP que ficaram fora da sessão.
    fn servers_left_out(&self, mut problems: Vec<String>, session: &Session) {
        problems.extend(session.mcp_left_out().iter().map(ToString::to_string));
        if problems.is_empty() {
            return;
        }
        for problem in &problems {
            tracing::warn!(%problem, "MCP server left out of the ACP agent session");
        }
        let _ = self.events.send(TurnEvent::McpServersLeftOut { problems });
    }

    /// Fecha o turno antes de o agente receber o prompt.
    async fn finish(&self, outcome: Outcome) -> Result<TurnOutcome, RuntimeError> {
        self.record_machine().await?;
        self.sync(false).await;
        let closed = self.reply.close(Vec::new(), final_state(outcome)).await?;
        Ok(TurnOutcome { turn: closed })
    }

    /// A sessão da thread: a que o runtime guarda aberta, se o processo dela não acabou, senão a
    /// guardada no banco, retomada sem replay, senão uma nova (G06, G07). Com `wants_server`, uma
    /// sessão viva aberta sem o `trama-env` é retomada com ele por `session/resume`, num agente que
    /// retoma sessões; num que não retoma, ela segue sem ele, e o turno usa o `ssh_config`.
    async fn session(
        &self,
        agent: &Agent,
        place: &Place,
        wants_server: bool,
    ) -> Result<Session, Failure> {
        let open = self
            .inner
            .agents
            .take_session(self.turn.thread_id, self.provider());
        if open
            .as_ref()
            .is_some_and(|(owner, _)| !agent.same_instance(owner))
        {
            return agent
                .open_session(&place.setup)
                .await
                .map_err(|error| agents::failure(self.provider(), &error));
        }
        if let Some((_, session)) = open
            && !session.has_ended()
            && session.binding().cwd == place.checkout_root
            && place
                .binding
                .as_ref()
                .is_none_or(|binding| *binding == session.binding())
        {
            let lacks_server = !session
                .mcp_servers()
                .iter()
                .any(|name| name == crate::environments::SERVER_NAME);
            let update_server = wants_server && lacks_server && agent.resumes_sessions();
            if !update_server && session.works_in(&place.additional) {
                return Ok(session);
            }
            // Um `session/resume` que falha, como numa falha passageira do agente, recusa o turno,
            // mas não descarta a sessão viva: o turno seguinte ainda a encontra.
            return match agent.resume_session(&place.setup, &session.binding()).await {
                Ok(resumed) => Ok(resumed),
                Err(error) => {
                    self.inner.agents.keep_session(
                        self.turn.thread_id,
                        self.provider(),
                        agent,
                        session,
                    );
                    Err(agents::failure(self.provider(), &error))
                }
            };
        }
        let opened = match &place.binding {
            Some(binding) => agent.resume_session(&place.setup, binding).await,
            None => agent.open_session(&place.setup).await,
        };
        opened.map_err(|error| agents::failure(self.provider(), &error))
    }

    /// Guarda o vínculo enquanto este turno está aberto; um executor encerrado não pode
    /// substituir a sessão do turno seguinte.
    async fn bind(&self, session: &Session) -> Result<SessionBinding, RuntimeError> {
        let binding = session.binding();
        let (thread, turn) = (self.turn.thread_id, self.turn.id);
        self.inner
            .db
            .write(thread, move |db, version| {
                db.bind_turn_session(turn, &binding, version)
            })
            .await
    }

    /// Manda o prompt do turno, com o transcript que a sessão ainda não viu antes dele e um
    /// `resource_link` por arquivo do checkout que ele cita (R19). Uma sessão cujo processo acabou
    /// é retomada no processo novo do agente antes do envio (G06).
    async fn prompt(
        &self,
        agent: &Agent,
        place: &Place,
        session: Session,
        transcript: &Transcript,
        environments: Option<&str>,
    ) -> (Session, Result<TurnStream, Failure>) {
        let setup = &place.setup;
        let (earlier, mut text) = split(transcript, self.turn.id);
        if let Some(environments) = environments {
            text = format!("{text}\n\n{environments}");
        }
        let mut links = references::resource_links(&text, place.checkout_id, &place.checkout_root);
        links.extend(self.image_links(transcript));
        let prompt = || {
            Prompt::new(text.clone())
                .in_turn(self.turn.id, &earlier)
                .with_links(links.clone())
        };
        match session.prompt(prompt(), self.cancel.clone()) {
            Ok(stream) => return (session, Ok(stream)),
            Err(PromptRefusal::Ended) => {}
            Err(refusal) => return (session, Err(refused(refusal))),
        }
        let resumed = match agent.resume_session(setup, &session.binding()).await {
            Ok(session) => session,
            Err(error) => return (session, Err(agents::failure(self.provider(), &error))),
        };
        let chosen = self.chosen_options().await.unwrap_or_default();
        let configured = match apply_model(&resumed, &self.turn.model).await {
            Ok(()) => {
                apply_options(&resumed, &chosen).await;
                Ok(())
            }
            Err(failure) => Err(failure),
        };
        let stream = match configured {
            Ok(()) => resumed
                .prompt(prompt(), self.cancel.clone())
                .map_err(refused),
            Err(failure) => Err(failure),
        };
        (resumed, stream)
    }

    /// Lê o turno do agente até o fim: repassa cada evento a quem lê o turno e grava o conteúdo
    /// externo a cada intervalo.
    async fn follow(
        &mut self,
        mut stream: TurnStream,
        session: &Session,
        stops: &mut mpsc::UnboundedReceiver<StopRequest>,
    ) -> Result<TurnEnd, RuntimeError> {
        let result = self.read(&mut stream, session, stops).await;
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

    async fn read(
        &mut self,
        stream: &mut TurnStream,
        session: &Session,
        stops: &mut mpsc::UnboundedReceiver<StopRequest>,
    ) -> Result<TurnEnd, RuntimeError> {
        let mut batch = tokio::time::interval(self.inner.flush_interval);
        batch.set_missed_tick_behavior(MissedTickBehavior::Delay);
        batch.reset();
        loop {
            tokio::select! {
                event = stream.next_with_replies() => match event {
                    Some((trama_acp::TurnEvent::End(end), _)) => return Ok(end),
                    Some((event, replies)) => self.receive(event, &replies).await?,
                    None => return Ok(lost_end(self.reply.content().to_vec())),
                },
                Some(request) = stops.recv() => self.children.stop(request, session),
                _ = batch.tick() => {
                    self.reply.flush().await?;
                    self.record_machine().await?;
                    self.children.flush().await;
                }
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
                for event in self.redaction.apply(event) {
                    self.external(event).await;
                }
                return Ok(());
            }
            Acp::Child { session_id, event } => {
                let redaction = self
                    .child_redactions
                    .entry(session_id.clone())
                    .or_insert_with(|| ExternalRedaction::new(self.inner.redactions()));
                for event in redaction.apply(event) {
                    self.flush_ending_child(&event).await;
                    self.children.child_event(session_id.clone(), event).await;
                }
                return Ok(());
            }
            // Os pedidos chegam à pessoa redigidos, e a resposta dela vai ao agente como veio.
            Acp::Permission(request) => TurnEvent::Permission(PermissionPrompt::new(
                self.redaction.permission(request),
                replies.clone(),
            )),
            Acp::Elicitation(request) => TurnEvent::Elicitation(ElicitationPrompt::new(
                self.redaction.elicitation(request),
                replies.clone(),
            )),
            Acp::ElicitationComplete { elicitation_id } => {
                TurnEvent::ElicitationComplete { elicitation_id }
            }
            Acp::Withdrawn(id) => TurnEvent::Withdrawn(id),
            Acp::Usage(usage) => {
                self.reported = Some(usage);
                return Ok(());
            }
            Acp::End(_) => return Ok(()),
        };
        // Quem consome pode ter parado de ler; o turno segue, e um pedido sem leitor vai ao agente
        // como `cancelled`.
        let _ = self.events.send(event);
        Ok(())
    }

    /// Aplica um evento externo já redigido às threads filhas e à resposta, e o repassa.
    async fn external(&mut self, event: ExternalEvent) {
        self.flush_ending_child(&event).await;
        self.children.parent_event(&event).await;
        self.reply.apply(event.clone());
        let _ = self.events.send(TurnEvent::External(event));
    }

    /// Delivers the last buffered content before the patch that ends the child's turn.
    async fn flush_ending_child(&mut self, event: &ExternalEvent) {
        let ExternalEvent::Subagent(patch) = event else {
            return;
        };
        let aborted = match patch.state {
            Patch::Set(SessionState::Idle) => false,
            Patch::Set(SessionState::Failed | SessionState::Stopped) => true,
            _ => return,
        };
        let session = &patch.session_id;
        if let Some(mut redaction) = self.child_redactions.remove(session) {
            for event in redaction.finish(aborted) {
                self.children.child_event(session.clone(), event).await;
            }
        }
    }

    /// Grava no transcript as mudanças de nível da máquina que ele ainda não tem, só para a
    /// pessoa (K28).
    async fn record_machine(&self) -> Result<(), RuntimeError> {
        match &self.machine {
            Some(notices) => crate::machine::save(&self.inner.db, &self.turn, None, notices).await,
            None => Ok(()),
        }
    }

    /// O agente do turno: o provider do modelo dele.
    fn provider(&self) -> &str {
        &self.turn.model.provider_id
    }

    fn watch_title(&self, session: &Session) {
        self.inner
            .agents
            .watch_title(&self.inner, self.turn.thread_id, session);
    }

    /// Leva as mudanças que o agente fez no disco à linha do tempo montada (G04) e grava o estado
    /// da árvore para o turno (#205).
    async fn sync(&self, attribute: bool) {
        let event = match self.sync_reserved(attribute).await {
            Ok(warnings) => TurnEvent::Synced { warnings },
            Err(error) => TurnEvent::SyncFailed {
                message: self.inner.redactions().text(&error).into_owned(),
            },
        };
        let _ = self.events.send(event);
    }

    /// Keep the editor's disk write and authorship on the same side of the end of the turn.
    async fn sync_reserved(&self, attribute: bool) -> Result<Vec<trama_db::SyncWarning>, String> {
        let reservation = crate::turn_versions::reserve(&self.inner, &self.turn).await?;
        let synced = crate::turn_versions::snapshot_reserved(
            &self.inner,
            &self.turn,
            trama_db::TurnMoment::End,
            &reservation,
        )
        .await;
        if attribute {
            if synced.is_ok() {
                crate::line_authors::acp_closed(&self.inner, &self.turn).await;
            }
            crate::external_edits::acp_closed(&self.inner, &self.turn).await;
        }
        synced
    }
}

/// O checkout e o workspace da thread e a sessão guardada dela.
fn place(db: &Db, thread: ThreadId, home: Option<&Path>) -> Result<Place, DbError> {
    let record = db.thread(thread)?;
    let checkout = db.checkout(record.checkout_id)?;
    let workspace = db
        .workspace_root(record.workspace_id)?
        .unwrap_or_else(|| checkout.root.clone());
    let scope = crate::virtual_workspace::thread_scope(db, thread)?;
    let start = scope.start();
    // The projects attached to the thread (#150) join the members as additional directories.
    let additional: Vec<PathBuf> = scope
        .roots()
        .into_iter()
        .filter(|root| *root != start && scope.folders().is_virtual())
        .chain(
            scope
                .attachments
                .iter()
                .chain(&scope.attached_members)
                .map(|member| member.root.clone()),
        )
        .collect();
    let mut setup = SessionSetup::new(thread, &start)
        .workspace(workspace)
        .additional_directories(additional.clone());
    if let Some(home) = home {
        setup = setup.home(home);
    }
    Ok(Place {
        checkout_id: checkout.id,
        checkout_root: start,
        additional,
        path_notice: crate::checkout_path::block(&scope),
        setup,
        binding: db.session_binding(thread)?,
    })
}

/// Sends the agent each option the thread chose that differs from the session's (#183), as the
/// reference applies the thread's desired `agent_config`. An option the session no longer has
/// stays out, and a refusal only goes to the log: the turn goes on with the agent's value.
async fn apply_options(session: &Session, chosen: &[(String, AgentOptionValue)]) {
    for (config_id, value) in chosen {
        apply_option(session, config_id, value).await;
    }
}

pub async fn apply_option(session: &Session, config_id: &str, value: &AgentOptionValue) {
    let Some(option) = session
        .config_options()
        .into_iter()
        .find(|option| option.config_id == config_id)
    else {
        return;
    };
    let setting = match value {
        AgentOptionValue::Select(value) => ConfigSetting::Select(value.clone()),
        AgentOptionValue::Boolean(value) => ConfigSetting::Boolean(*value),
    };
    let same = match (&option.value, &setting) {
        (ConfigValue::Select { current_value, .. }, ConfigSetting::Select(value)) => {
            current_value == value
        }
        (ConfigValue::Boolean { current_value }, ConfigSetting::Boolean(value)) => {
            current_value == value
        }
        _ => false,
    };
    if !same && let Err(error) = session.set_config(config_id, setting).await {
        tracing::warn!(%error, config_id, "the agent refused the option the thread chose");
    }
}

/// Aplica o modelo da thread na config option de modelo da sessão, quando ele não é o atual
/// (G10). Uma sessão sem opção de modelo fica no modelo do agente.
async fn apply_model(session: &Session, model: &ModelRef) -> Result<(), Failure> {
    let (provider, model) = (model.provider_id.as_str(), model.model_id.as_str());
    let Some(option) = model_option(&session.config_options()).cloned() else {
        return Ok(());
    };
    if model == agents::CONFIGURED_MODEL && !offers(&option, model) {
        return Ok(());
    }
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
            _ => agents::failure(provider, &error),
        })
}

impl AcpTurn {
    /// The options the thread chose for the turn's agent (#183).
    async fn chosen_options(&self) -> Result<Vec<(String, AgentOptionValue)>, RuntimeError> {
        let thread = self.turn.thread_id;
        let provider = self.provider().to_owned();
        self.inner
            .db
            .run(move |db| db.agent_options(thread, &provider))
            .await
    }

    /// The images the person sent in the turn, as `resource_link`s to their assets: the agent
    /// reads them with its own tools (L40).
    fn image_links(&self, transcript: &Transcript) -> Vec<trama_acp::ResourceLink> {
        let instance = &self.inner.instance;
        let thread = self.turn.thread_id;
        transcript
            .turns
            .iter()
            .filter(|record| record.turn.id == self.turn.id)
            .flat_map(|record| &record.messages)
            .filter(|message| message.role == Role::User)
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Image(image) => {
                    let path = crate::assets::file(instance, thread, &image.asset).ok()?;
                    let uri = url::Url::from_file_path(path).ok()?;
                    Some(trama_acp::ResourceLink {
                        name: image.asset.clone(),
                        uri: uri.to_string(),
                    })
                }
                _ => None,
            })
            .collect()
    }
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
                ContentBlock::Attachment(attachment) => Some(attachment.as_inline_text()),
                ContentBlock::Comments(comments) => Some(comments.as_model_text()),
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
