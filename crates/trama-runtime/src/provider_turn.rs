//! O turno de provider em rodadas (H04, H28): cada rodada manda um request montado do transcript
//! gravado e roda as tools que o modelo pede; o turno termina quando o modelo para sem pedir
//! tool, e o fim do último stream fecha o turno. O turno fica reservado para o runtime enquanto
//! anda (H10), e um limite de uso com horário de volta o deixa em `waiting` até lá (H07, D17).

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;
use trama_core::{
    CacheHistory, ContentBlock, Message, MessageId, Role, StopReason, Timestamp, TokenUsage, Turn,
    TurnState,
};
use trama_db::TurnReply;
use trama_llm::{CancellationToken, Failure, Outcome, Request};

use crate::cache_break;
use crate::checkout_threads;
use crate::compaction::{CompactionSettings, Compactor, Prepared, View};
use crate::environments::{self, TurnEnvironments};
use crate::external_edits::{self, ExternalEditsSettings};
use crate::hooks;
use crate::instruction_hooks;
use crate::machine;
use crate::mcp::{self, McpSettings};
use crate::mcp_elicitation;
use crate::model::TurnModel;
use crate::model_switch;
use crate::owner;
use crate::projection;
use crate::reload::Reload;
use crate::repeat_guard::{self, RepeatGuard, Verdict};
use crate::round::{self, Round, RoundEnd, TurnContext};
use crate::runtime::Inner;
use crate::session;
use crate::skills::{self, SkillSettings};
use crate::stop_hook::{
    self, Ending, MAX_STOP_CONTINUATIONS, MAX_STOP_CONTINUATIONS_SETTING, Stops,
};
use crate::system_prompt;
use crate::tool_batch;
use crate::tools::{self, TerminalSettings};
use crate::transcript;
use crate::turn_end;
use crate::usage;
use crate::{RuntimeError, Settings, SettingsError, TurnEvent, TurnOutcome};
use crate::{disk_state, lease};

/// A setting da retomada automática (D17), ligada por padrão.
///
/// Ligada, um limite de uso com horário de volta espera em `waiting` e retoma o turno no horário;
/// desligada, o turno termina `failed` com o horário gravado.
pub const AUTO_RESUME_SETTING: &str = "auto_resume";

/// Com o que um turno de provider começa: as settings do workspace e os ambientes do turno.
#[derive(Debug, Clone)]
pub struct TurnStart {
    pub settings: TurnSettings,
    pub environments: TurnEnvironments,
    /// The runtime that runs the turn, for what its tools start beside it, as a native
    /// subagent's turn (#184); `None` leaves those tools refusing.
    pub runtime: Option<crate::runtime::WeakRuntime>,
}

/// O que as settings do workspace decidem num turno de provider.
#[derive(Debug, Clone)]
pub struct TurnSettings {
    /// A [`AUTO_RESUME_SETTING`].
    pub auto_resume: bool,
    /// O método da compactação da thread e os parâmetros do Jev (H25, H26).
    pub compaction: CompactionSettings,
    /// As do terminal.
    pub terminal: TerminalSettings,
    /// As do MCP, divididas entre os turnos que a fila abre.
    pub mcp: Arc<McpSettings>,
    /// O limite de vezes seguidas que o `Stop` continua o turno, a
    /// [`MAX_STOP_CONTINUATIONS_SETTING`]; 0 tira o limite.
    pub max_stop_continuations: u32,
    /// As das edições externas (#128).
    pub external_edits: ExternalEditsSettings,
}

impl TurnSettings {
    /// As settings do turno; um valor do tipo errado é recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self {
            auto_resume: settings.get(AUTO_RESUME_SETTING)?.unwrap_or(true),
            compaction: CompactionSettings::read(settings)?,
            terminal: TerminalSettings::read(settings)?,
            mcp: Arc::new(McpSettings::read(settings)?),
            max_stop_continuations: settings
                .get(MAX_STOP_CONTINUATIONS_SETTING)?
                .unwrap_or(MAX_STOP_CONTINUATIONS),
            external_edits: ExternalEditsSettings::read(settings)?,
        })
    }
}

/// Reserva o turno e o executa. Sem o modelo pronto, como quando o catálogo do provider falhou,
/// o turno termina com a falha. Se outro processo o encerrou porque a reserva venceu, vale o que
/// ele gravou, e o `StopFailure` é dele.
///
/// O `StopFailure` do turno que este runtime fecha dispara depois que a reserva sai: a renovação
/// de um turno fechado cancelaria o turno, e com ele os hooks.
pub async fn run(
    inner: Arc<Inner>,
    turn: Turn,
    model: Result<TurnModel, Failure>,
    begun: TurnStart,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    let ran = Box::pin(rounds(
        Arc::clone(&inner),
        turn.clone(),
        model,
        begun,
        cancel.clone(),
        events.clone(),
    ));
    run_leased(&inner, &turn, cancel, events, ran).await
}

/// Records a preparation failure before sending any request for the turn.
pub async fn fail_before_start(
    inner: &Inner,
    turn: &Turn,
    failure: Failure,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    let failed = async {
        crate::turn_versions::sync_turn(inner, turn, trama_db::TurnMoment::Start, &events).await;
        let state = round::final_state(Outcome::Failed(failure));
        close(inner, turn, None, state, None, None, &events).await
    };
    run_leased(inner, turn, cancel, events.clone(), failed).await
}

async fn run_leased(
    inner: &Inner,
    turn: &Turn,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
    operation: impl Future<Output = Result<TurnOutcome, RuntimeError>>,
) -> Result<TurnOutcome, RuntimeError> {
    let mut closed_here = false;
    let outcome = lease::run(inner, turn.id, cancel.clone(), async {
        let outcome = operation.await?;
        closed_here = true;
        Ok(outcome)
    })
    .await?;
    transcript::sync(inner, turn.thread_id).await;
    if closed_here {
        turn_end::closed(inner, &outcome.turn, events, &cancel).await;
    }
    Ok(outcome)
}

async fn rounds(
    inner: Arc<Inner>,
    turn: Turn,
    model: Result<TurnModel, Failure>,
    TurnStart {
        settings,
        environments,
        runtime,
    }: TurnStart,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    Box::pin(crate::turn_versions::sync_turn(
        &inner,
        &turn,
        trama_db::TurnMoment::Start,
        &events,
    ))
    .await;
    let model = match model {
        Ok(model) => model,
        Err(failure) => {
            let state = round::final_state(Outcome::Failed(failure));
            return close(&inner, &turn, None, state, None, None, &events).await;
        }
    };
    let begun = TurnStart {
        environments: environments.with_events(events.clone()),
        settings,
        runtime,
    };
    let (context, system, settings) =
        Box::pin(start(inner, turn, &model, begun, cancel, events)).await?;
    Box::pin(follow_rounds(
        context,
        model,
        Reload::new(settings),
        &system,
    ))
    .await
}

/// As rodadas do turno até ele fechar. Cada rodada relê as settings (H53) e o transcript, com as
/// mensagens que a fila entregou, e o passa pelo compactador das settings dela.
async fn follow_rounds(
    mut context: TurnContext,
    mut model: TurnModel,
    mut reload: Reload,
    system: &SystemPrompt,
) -> Result<TurnOutcome, RuntimeError> {
    let mut usage = None;
    let mut round_index = 0;
    let mut retry_attempts = 0;
    let mut guard = RepeatGuard::default();
    let mut disk = None;
    let mut warning = None;
    let mut stops = Stops::default();
    // Se a rodada anterior compactou a thread (nativa, resumo ou Jev): o que o modelo vê mudou e
    // a rodada seguinte reenvia o que depende dele, como o bloco de ambientes (J48).
    let mut after_compaction = false;
    loop {
        let opening = round_index == 0;
        context.round.store(round_index, Ordering::Relaxed);
        begin_round(
            &mut context,
            &mut model,
            &mut reload,
            opening,
            after_compaction,
        )
        .await?;
        let _answering = mcp_elicitation::answer(&context);
        let (context, model) = (&context, &model);
        let build = |view| request(context, model, view, &system.text, warning.as_ref());
        let (prepared, history) =
            prepared_round(context, model, &reload.settings.compaction, build).await?;
        let Prepared {
            request,
            through,
            compacted,
            compactions,
            usage: compact_usage,
        } = prepared;
        usage = added(usage, compact_usage);
        let Some(mut request) = request else {
            return closing(context, None, TurnState::Cancelled, usage).await;
        };
        record_image_warning(context, model, &request.messages).await?;
        request.retry_attempts = retry_attempts;
        let Sent {
            mut round,
            end,
            measured,
        } = send(context, model, request, system, compactions, history).await?;
        usage = added(usage, measured);
        round_index += 1;
        let end = end?;
        after_compaction = compacted_round(context, &mut round, compacted, through, &end).await?;
        stops.round(&end);
        let (reply, state) =
            if let Some(state) = brake(context, &mut guard, &mut disk, &mut warning, &end).await? {
                (None, state)
            } else {
                match after_round(context, end, usage, &mut retry_attempts).await? {
                    ControlFlow::Continue(()) => continue,
                    ControlFlow::Break(closing) => closing,
                }
            };
        let limit = reload.settings.max_stop_continuations;
        if let Ending::Close(reply) = ending(context, &mut stops, reply, &state, limit).await? {
            return closing(context, reply, state, usage).await;
        }
    }
}

/// O request da rodada pelo compactador das settings dela, montado por `build` a partir do
/// transcript gravado, e o histórico de cache do modelo, que vale para a rodada inteira: o resumo
/// e o Jev gravam sem impressão.
async fn prepared_round(
    context: &TurnContext,
    model: &TurnModel,
    settings: &CompactionSettings,
    build: impl Fn(View) -> Request + Sync,
) -> Result<(Prepared, Option<CacheHistory>), RuntimeError> {
    let history = cache_break::history(context).await?;
    let thread = context.turn.thread_id;
    // The thread's own compaction modes, as it has them at this round (#180).
    let (transcript, modes, subagent) = context
        .inner
        .db
        .run(move |db| {
            Ok((
                db.load_transcript(thread)?,
                db.compaction_modes(thread)?,
                db.subagent_parent(thread)?.is_some(),
            ))
        })
        .await?;
    let settings = settings.clone().for_thread(modes, subagent);
    let compactor = Compactor::for_turn(context, model, &settings, history.as_ref());
    let prepared = compactor.prepare(context, model, transcript, build).await?;
    Ok((prepared, history))
}

/// Se a rodada compactou a thread, antes do request (resumo ou Jev) ou com o marcador nativo
/// gravado no fim dela (`compacted`): o que o modelo vê mudou, e a rodada seguinte reenvia o que
/// depende dele, como o bloco de ambientes (J48).
async fn compacted_round(
    context: &TurnContext,
    round: &mut Round<'_>,
    compacted: bool,
    through: Option<MessageId>,
    end: &RoundEnd,
) -> Result<bool, RuntimeError> {
    let native = Compactor::finish_round(context, round.take_compacted(), through, end).await?;
    Ok(compacted || native)
}

/// A rodada que o request levou: o fim dela, que pode ter falhado, e o uso medido dela.
struct Sent<'a> {
    round: Round<'a>,
    end: Result<RoundEnd, RuntimeError>,
    measured: Option<TokenUsage>,
}

/// Manda o request da rodada e segue o stream até o fim; grava o uso medido, mesmo quando a
/// rodada falhou no meio (J26), e, quando uma tentativa valeu, a impressão de cache do request e a
/// comparação dele com o `history` (J36). A tentativa de uma rodada refeita depois das tools não
/// valeu.
async fn send<'a>(
    context: &'a TurnContext,
    model: &TurnModel,
    request: Request,
    system: &SystemPrompt,
    compactions: u32,
    history: Option<CacheHistory>,
) -> Result<Sent<'a>, RuntimeError> {
    let stamp = cache_break::stamp_of(context, model, &request, &system.sections, compactions);
    let requested_ttl = stamp.print.parameters.ttl;
    let requested_at = context.inner.clock.now();
    let mut round = Round::new(context);
    let end = round
        .run(model.provider.stream(request, context.cancel.clone()))
        .await;
    let valid = matches!(&end, Ok(end) if !matches!(end, RoundEnd::Retry { .. }));
    let measured = usage::record_round(
        context,
        requested_at,
        requested_ttl,
        round.attempts(),
        valid.then(|| stamp.clone()),
    )
    .await?;
    if valid {
        cache_break::check(context, history, stamp, requested_at, round.valid_attempt()).await?;
    }
    Ok(Sent {
        round,
        end,
        measured,
    })
}

/// O que fazer com o turno que ia fechar em `state`: o `Stop` pode continuá-lo, e depois um
/// `asyncRewake` que saiu com 2 o acorda.
async fn ending(
    context: &TurnContext,
    stops: &mut Stops,
    reply: Option<TurnReply>,
    state: &TurnState,
    limit: u32,
) -> Result<Ending, RuntimeError> {
    match stops.stop(context, reply, state, limit).await? {
        Ending::Close(reply) => stop_hook::rewake(context, reply, state).await,
        Ending::Continue => Ok(Ending::Continue),
    }
}

/// O que cada rodada faz antes do request: relê as settings (H53), dispara o `SessionStart` na
/// primeira rodada da thread no processo (I08) e, na primeira do turno (`opening`), o
/// `InstructionsLoaded` dos arquivos de instruções que entraram ou mudaram (I42) e o
/// `PostModelSwitch` de um modelo novo (I43), grava o que os hooks em segundo plano deixaram e
/// acrescenta ao JSONL da thread o que ela gravou até aqui (I20). Depois de uma compactação da
/// thread na rodada anterior, reenvia o bloco de ambientes, que o marcador pode ter tirado do
/// contexto do modelo (J48). Toda rodada confere as outras threads do checkout (#127) e varre o
/// checkout atrás das edições externas (#128).
async fn begin_round(
    context: &mut TurnContext,
    model: &mut TurnModel,
    reload: &mut Reload,
    opening: bool,
    after_compaction: bool,
) -> Result<(), RuntimeError> {
    reload.round(context, model).await?;
    // A compaction between turns (#151) took the blocks out of the model's context as one in a
    // round does: the opening round sends them again.
    let (thread, index) = (context.turn.thread_id, context.turn.index);
    let compacted_between_turns = opening
        && context
            .inner
            .db
            .run(move |db| db.follows_manual_compaction(thread, index))
            .await?;
    session::start(context, opening, compacted_between_turns).await?;
    if opening {
        opened(context, compacted_between_turns).await?;
    } else if after_compaction {
        environments::after_compaction(context).await?;
    }
    let resent = (after_compaction && !opening) || compacted_between_turns;
    state_blocks(context, reload, resent).await?;
    hooks::deliver_later(context).await?;
    machine::deliver(context).await?;
    crate::agent_terminals::deliver(context).await?;
    transcript::sync(&context.inner, context.turn.thread_id).await;
    Ok(())
}

/// What the opening round of the turn fires and sends: the `InstructionsLoaded`, the
/// `PostModelSwitch` and the environment block, which goes again after a compaction between
/// turns (#151) even unchanged.
async fn opened(
    context: &mut TurnContext,
    compacted_between_turns: bool,
) -> Result<(), RuntimeError> {
    instruction_hooks::opened(context).await?;
    model_switch::opened(context).await?;
    let sent = environments::opened(context).await?;
    if compacted_between_turns && !sent {
        environments::after_compaction(context).await?;
    }
    Ok(())
}

/// Os blocos de estado do fim do contexto que cada rodada confere (ADR 0007): as outras threads
/// do checkout (#127), o checkout isolado (#129) e as edições externas (#128). Com `resent`, a
/// rodada vem depois de uma compactação e reenvia o que vale.
async fn state_blocks(
    context: &mut TurnContext,
    reload: &Reload,
    resent: bool,
) -> Result<(), RuntimeError> {
    crate::checkout_path::round(context, resent).await?;
    checkout_threads::round(context, resent).await?;
    crate::isolation::round(context, resent).await?;
    external_edits::round(context, &reload.settings.external_edits).await
}

/// Leva o turno a `streaming` e monta o que as rodadas dividem: as tools do modelo, o prompt de
/// sistema e as instruções aninhadas do turno. Devolve também as settings, que as rodadas relêem.
async fn start(
    inner: Arc<Inner>,
    turn: Turn,
    model: &TurnModel,
    TurnStart {
        settings,
        environments,
        runtime,
    }: TurnStart,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<(TurnContext, SystemPrompt, TurnSettings), RuntimeError> {
    let (thread, id) = (turn.thread_id, turn.id);
    let (scope, settings_root) = inner
        .db
        .write(thread, move |db, version| {
            db.advance_turn(id, TurnState::Streaming, None, version)?;
            let workspace = db.thread(thread)?.workspace_id;
            let scope = crate::virtual_workspace::thread_scope(db, thread)?;
            Ok((scope, db.workspace_root(workspace)?))
        })
        .await?;
    let (members, start) = crate::tools::members_of(&scope);
    let external_edits = external_edits::for_turn(&inner, thread, &scope);
    let folders = scope.roots();
    let root = scope.root;
    let workspace_root = settings_root.clone().unwrap_or_else(|| root.clone());
    owner::read_queue(&inner, &turn, &events).await?;
    let mcp::TurnMcp {
        tools,
        servers,
        hooks: mcp,
        ..
    } = mcp::turn_tools(
        &inner,
        thread,
        &root,
        &settings.mcp,
        model.model.freeform_tools,
    )
    .await;
    let (mut sections, instruction_files, instructions) =
        system_prompt::for_turn(&inner, &turn, servers.as_deref()).await?;
    let skill_settings = SkillSettings::read(&inner.live_settings(settings_root.as_deref())?)?;
    let window = model.model.context_window;
    let (skills, listing) = skills::for_turn(&inner, &turn, &skill_settings, window).await?;
    let native = inner.db.run(move |db| db.native_child(thread)).await?;
    let live = inner.live_settings(settings_root.as_deref())?;
    let subagents = crate::subagents::TurnSubagents::read(&live, native.as_ref())?;
    let tools = skills.tools(crate::subagents::offered(
        crate::isolation::tool::offered(tools),
        &subagents,
    ));
    let profile = native.as_ref().and_then(|child| {
        let profiles = crate::subagent_profiles::Profiles::read(&live).ok()?;
        profiles.get(Some(&child.profile)).ok().cloned()
    });
    sections.extend(crate::subagents::sections(
        &subagents,
        native.as_ref(),
        profile.as_ref(),
    ));
    sections.extend(listing);
    let system = SystemPrompt {
        text: system_prompt::joined(&sections),
        sections: system_prompt::section_hashes(&sections),
    };
    let watch = machine::watch(&inner, turn.id, folders, events.clone(), true).await;
    let context = TurnContext {
        machine: Arc::new(watch),
        tools,
        inner,
        turn,
        cancel,
        events,
        root,
        members,
        start,
        attached: Vec::new(),
        workspace_root,
        settings_root,
        instructions,
        instruction_files,
        auto_resume: settings.auto_resume,
        terminal: settings.terminal,
        skills,
        hooks: Arc::default(),
        hook_warnings: Arc::default(),
        mcp,
        model: model.clone(),
        prompt_cache: None,
        environments: Arc::new(environments),
        round: Arc::default(),
        external_edits,
        images_noticed: AtomicBool::new(false),
        subagents,
        runtime,
    };
    Ok((context, system, settings))
}

/// O prompt de sistema do turno e o hash de cada seção dele, para a impressão de cache.
struct SystemPrompt {
    text: String,
    sections: Vec<trama_core::NamedHash>,
}

/// Conta a rodada que terminou no freio de repetição (H15): grava no transcript o aviso, que o
/// modelo lê na rodada seguinte, ou, depois dele, o aviso de parada. Devolve o estado final quando
/// o turno para. Mensagens da fila reiniciam o freio, sem contar a rodada que as antecedeu.
async fn brake(
    context: &TurnContext,
    guard: &mut RepeatGuard,
    disk: &mut Option<u64>,
    warning: &mut Option<Message>,
    end: &RoundEnd,
) -> Result<Option<TurnState>, RuntimeError> {
    if matches!(end, RoundEnd::Close { .. }) {
        return Ok(None);
    }
    if matches!(end, RoundEnd::Tools)
        && owner::read_queue(&context.inner, &context.turn, &context.events).await?
    {
        *guard = RepeatGuard::default();
        *disk = None;
        *warning = None;
        return Ok(None);
    }
    let (thread, id) = (context.turn.thread_id, context.turn.id);
    let transcript = context
        .inner
        .db
        .run(move |db| db.load_transcript(thread))
        .await?;
    let calls = repeat_guard::last_round(&transcript, &context.tools);
    if calls.iter().any(|call| call.edited) {
        *guard = RepeatGuard::default();
        *disk = None;
        *warning = None;
        return Ok(None);
    }
    if !matches!(end, RoundEnd::Tools) {
        return Ok(None);
    }
    let current = disk_state::snapshot(context.root.clone()).await;
    if current.is_none() || disk.is_some_and(|previous| Some(previous) != current) {
        guard.disk_changed();
    }
    *disk = current;
    let verdict = guard.observe(&calls);
    if current.is_none() {
        guard.disk_changed();
    }
    let (notice, event, end) = match verdict {
        Verdict::Continue => return Ok(None),
        Verdict::Warn { name } => (
            repeat_guard::warning(&name),
            TurnEvent::RepeatedToolCall { name },
            None,
        ),
        // O último pedido do modelo foi de tools; o turno para sem mandar os resultados a ele.
        Verdict::Stop { name } => (
            repeat_guard::stopped(&name),
            TurnEvent::ToolLoopStopped { name },
            Some(TurnState::Completed {
                stop: StopReason::ToolUse,
            }),
        ),
    };
    let content = vec![ContentBlock::Text { text: notice }];
    *warning = Some(
        context
            .inner
            .db
            .write(thread, move |db, version| {
                db.append_message(id, Role::User, content.clone(), version)
            })
            .await?,
    );
    context.notify(event);
    Ok(end)
}

/// O que o turno faz depois da rodada: mais uma, depois de uma rodada com tools que o
/// `PostToolBatch` não encerrou, de um retry ou da volta do limite de uso, ou fechar.
async fn after_round(
    context: &TurnContext,
    end: RoundEnd,
    usage: Option<TokenUsage>,
    retry_attempts: &mut u32,
) -> Result<ControlFlow<(Option<TurnReply>, TurnState)>, RuntimeError> {
    let closing = match end {
        RoundEnd::Tools => {
            *retry_attempts = 0;
            return Ok(match tool_batch::fire(context).await? {
                Some(state) => ControlFlow::Break((None, state)),
                None => ControlFlow::Continue(()),
            });
        }
        RoundEnd::Retry { attempt, wait } => {
            *retry_attempts = attempt;
            tokio::select! {
                () = tokio::time::sleep(wait) => return Ok(ControlFlow::Continue(())),
                () = context.cancel.cancelled() => (None, TurnState::Cancelled),
            }
        }
        RoundEnd::Wait { resume_at, reply } => {
            if wait_for_limit(context, reply, resume_at, usage).await? {
                return Ok(ControlFlow::Continue(()));
            }
            (None, TurnState::Cancelled)
        }
        RoundEnd::Close { state, reply } => (reply, state),
    };
    Ok(ControlFlow::Break(closing))
}

/// Espera o limite de uso voltar (H07, D17): grava o turno em `waiting` com a resposta e o uso até
/// aqui, espera o horário de volta e leva o turno de volta a `streaming`. Devolve `false` se o
/// turno foi cancelado durante a espera.
async fn wait_for_limit(
    context: &TurnContext,
    reply: TurnReply,
    resume_at: Timestamp,
    usage: Option<TokenUsage>,
) -> Result<bool, RuntimeError> {
    let (thread, id) = (context.turn.thread_id, context.turn.id);
    context
        .inner
        .db
        .write(thread, move |db, version| {
            db.pause_turn(id, Some(reply.clone()), resume_at, usage, version)
        })
        .await?;
    crate::inbox::notify(
        &context.inner,
        crate::InstanceEvent::TurnWaiting {
            thread,
            turn: id,
            resume_at,
        },
    )
    .await;
    context.notify(TurnEvent::Waiting { resume_at });
    if !until(context, resume_at).await {
        return Ok(false);
    }
    context
        .inner
        .db
        .write(thread, move |db, version| db.resume_turn(id, version))
        .await?;
    context.notify(TurnEvent::Resumed);
    Ok(true)
}

/// Espera o relógio chegar a `resume_at`, conferindo-o a cada intervalo: o relógio do sistema
/// anda enquanto o computador dorme, e a espera do tokio não. Devolve `false` se o turno é
/// cancelado antes.
async fn until(context: &TurnContext, resume_at: Timestamp) -> bool {
    loop {
        let now = context.inner.clock.now();
        let left = resume_at.as_millis().saturating_sub(now.as_millis());
        let Ok(left @ 1..) = u64::try_from(left) else {
            return true;
        };
        let nap = Duration::from_millis(left).min(context.inner.resume_check);
        tokio::select! {
            () = tokio::time::sleep(nap) => {}
            () = context.cancel.cancelled() => return false,
        }
    }
}

/// O request da rodada, montado da thread como o último marcador a deixa, com o prompt de sistema
/// e as tools do turno.
fn request(
    context: &TurnContext,
    model: &TurnModel,
    view: View,
    system: &str,
    warning: Option<&Message>,
) -> Request {
    let turn = &context.turn;
    let mut messages = view.messages;
    // Keep the persisted warning literal when a compaction replaces its message.
    if let Some(warning) = warning
        && !messages.iter().any(|message| message.id == warning.id)
    {
        messages.push(warning.clone());
    }
    if !model.model.freeform_tools {
        projection::freeform_as_json(&mut messages);
    }
    if model.model.images {
        crate::assets::fill(&context.inner.instance, turn.thread_id, &mut messages);
    }
    let mut request = Request::new(&turn.model.model_id, messages, model.max_output_tokens());
    request.compacted = view.native;
    request.thinking = model.thinking();
    request.system = Some(system.to_owned());
    request.thread = Some(turn.thread_id);
    request.prompt_cache = context.prompt_cache;
    request.tools = context.tools.definitions();
    if context.terminal.sandbox {
        tools::describe_sandbox(&mut request.tools);
    }
    request
}

async fn record_image_warning(
    context: &TurnContext,
    model: &TurnModel,
    messages: &[Message],
) -> Result<(), RuntimeError> {
    if model.model.images || context.images_noticed.load(Ordering::Relaxed) {
        return Ok(());
    }
    let turn = context.turn.id;
    let count = crate::assets::count(messages.iter().filter(|message| message.turn_id == turn));
    if count != 0 {
        let recorded = context
            .inner
            .db
            .run(move |db| db.record_images_not_sent(turn, count))
            .await?;
        context.images_noticed.store(true, Ordering::Relaxed);
        if recorded {
            context.notify(TurnEvent::ImagesNotSent { count });
        }
    }
    Ok(())
}

/// Fecha o turno das rodadas, depois de gravar as mudanças do uso da máquina que o transcript
/// ainda não tem.
async fn closing(
    context: &TurnContext,
    reply: Option<TurnReply>,
    state: TurnState,
    usage: Option<TokenUsage>,
) -> Result<TurnOutcome, RuntimeError> {
    machine::record(context, None).await?;
    // Only a native child's Stop decides its report to the parent (L123): elsewhere a reply that
    // completed is kept as completed.
    let stop = context
        .subagents
        .profile()
        .is_some()
        .then_some(&context.cancel);
    close(
        &context.inner,
        &context.turn,
        reply,
        state,
        usage,
        stop,
        &context.events,
    )
    .await
}

/// Fecha o turno: a resposta final, o estado e o uso de todas as rodadas numa transação só. With
/// `stop`, a turn that completed after that cancellation fired is recorded cancelled.
async fn close(
    inner: &Inner,
    turn: &Turn,
    reply: Option<TurnReply>,
    state: TurnState,
    usage: Option<TokenUsage>,
    stop: Option<&CancellationToken>,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    crate::turn_versions::sync_turn(inner, turn, trama_db::TurnMoment::End, events).await;
    let id = turn.id;
    let stop = stop.cloned();
    let closed = inner
        .db
        .write(turn.thread_id, move |db, version| {
            let stopped = stop.as_ref().is_some_and(CancellationToken::is_cancelled);
            let state = if stopped && matches!(state, TurnState::Completed { .. }) {
                TurnState::Cancelled
            } else {
                state.clone()
            };
            db.close_turn(id, reply.clone(), state, usage, version)
        })
        .await?;
    Ok(TurnOutcome { turn: closed })
}

/// A soma do uso de duas rodadas, campo a campo.
pub const fn added(a: Option<TokenUsage>, b: Option<TokenUsage>) -> Option<TokenUsage> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.plus(b)),
        (Some(usage), None) | (None, Some(usage)) => Some(usage),
        (None, None) => None,
    }
}
