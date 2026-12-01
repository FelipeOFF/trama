//! O `trama run`: um turno numa thread nova do workspace do diretório atual, ou numa thread que
//! já existe (H03).
//!
//! Numa thread com turno aberto, o prompt entra na fila e o processo sai dizendo isso (H08); com
//! `--now`, o processo cancela o turno aberto e executa um turno novo com a fila e o prompt (D16).
//! O processo dono do turno executa também os turnos que a fila abre, até a thread ficar sem turno
//! aberto, e sai com o código do último (D15).
//!
//! O primeiro Ctrl-C cancela o turno, que termina `cancelled` com o parcial gravado; o segundo
//! sai na hora, sem esperar o cancelamento, e a reserva vencida encerra o turno depois (H22, H10).
//! Se o prompt só entrou na fila, o Ctrl-C sai com 130, mantendo a mensagem e o turno do outro
//! processo (H36).
//!
//! Depois de mostrar o desfecho do turno, ou a mensagem que entrou na fila, o processo espera o
//! pedido do título da thread, que roda em paralelo com o turno (H19). Um Ctrl-C durante essa
//! espera sai na hora, com o código do turno ou da fila.
//!
//! Ao sair, inclusive depois do Ctrl-C, o processo fecha o runtime, e o `SessionEnd` dispara para
//! a thread que ele executou (I08), com os avisos dos hooks no stderr. Um Ctrl-C durante o
//! fechamento sai sem esperar os hooks.
//!
//! With the desktop app open, the run goes through the app's socket (L02, #139): the app runs the
//! turn in its runtime, shows it live in its window, and the CLI shows it as it would its own. The
//! CLI still waits for the thread's title. A request the
//! CLI does not answer stays open in the app. With no app, or one that does not answer, and with
//! `--sandbox`, which changes the settings of the process that runs the turn, the CLI opens its
//! own runtime, as before. Running alone without a terminal or with `--json`, it leaves each
//! request to the app that is open, which answers it, and cancels it with no app (#180).

use std::future::Future;
use std::io;
use std::path::PathBuf;

use trama_core::{QueuedMessage, ThreadId};
use trama_runtime::ipc::{Client, ErrorKind, WorkspaceNotes};
use trama_runtime::{
    Instance, Options, Prompt, Runtime, RuntimeError, SANDBOX_SETTING, Sent, TurnEvent, TurnHandle,
    TurnOutcome,
};

use crate::args::RunArgs;
use crate::extensions::{self, CurrentDirError};
use crate::interrupts::Interrupts;
use crate::output::{self, Output, QueuedFlags};
use crate::redacting::{Redacting, Shared};
use crate::requests::{self, Asker, Background, LeftToApp};

/// Por que o `trama run` parou antes do fim do turno.
#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error("o prompt está vazio: passe o prompt como argumento ou pelo stdin")]
    EmptyPrompt,
    #[error("não foi possível ler o prompt do stdin: {0}")]
    Stdin(io::Error),
    #[error(transparent)]
    CurrentDir(#[from] CurrentDirError),
    #[error(
        "nenhuma thread para continuar em {}: rode o trama run sem --continue para abrir uma",
        .0.display()
    )]
    NothingToContinue(PathBuf),
    #[error("não foi possível ouvir o Ctrl-C: {0}")]
    Interrupts(io::Error),
    /// O segundo Ctrl-C: o processo sai sem esperar o turno terminar.
    #[error("o processo saiu sem esperar o turno terminar")]
    Abandoned,
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl RunError {
    /// O código de saída: o prompt vazio, um provider ou modelo que não existe e settings que não
    /// valem são erros de uso, e um prompt que um hook recusou tem o código próprio.
    const fn status(&self) -> u8 {
        match self {
            Self::EmptyPrompt => output::USAGE,
            Self::Runtime(
                RuntimeError::PromptBlocked { .. }
                | RuntimeError::ExpansionRefused { .. }
                | RuntimeError::App {
                    kind: ErrorKind::Blocked,
                    ..
                },
            ) => output::BLOCKED,
            Self::Runtime(error) if error.is_usage() => output::USAGE,
            Self::Abandoned => output::CANCELLED,
            Self::Stdin(_)
            | Self::CurrentDir(_)
            | Self::NothingToContinue(_)
            | Self::Interrupts(_)
            | Self::Runtime(_) => output::FAILED,
        }
    }
}

/// O que o `trama run` fez com o prompt.
enum Ran {
    /// Executou o turno até o fim.
    Turn(TurnOutcome),
    /// O prompt entrou na fila do turno aberto da thread (H08).
    Queued {
        message: QueuedMessage,
        interrupted: bool,
    },
}

/// O que o `trama run` mostra, com o stdout e o stderr redigidos.
type Shown = Output<Redacting<io::Stdout>, Redacting<io::Stderr>>;

/// Who runs the turn: a runtime of this process, or the open app over its socket (#139).
enum Engine {
    Own(Runtime),
    App(Client),
}

/// Roda o turno e devolve o código de saída do processo.
pub async fn run(args: RunArgs) -> u8 {
    let redactions = Shared::default();
    let mut output = Output::new(
        Redacting::new(io::stdout(), redactions.clone()),
        Redacting::new(io::stderr(), redactions.clone()),
        args.json,
    );
    match execute(args, &redactions, &mut output).await {
        Ok(status) => status,
        Err(RunError::Abandoned) => {
            output.abandoned();
            output::CANCELLED
        }
        Err(error) => {
            output.error(&error);
            error.status()
        }
    }
}

/// Manda o prompt, mostra o desfecho do turno ou a mensagem na fila e espera os pedidos auxiliares;
/// devolve o código de saída.
async fn execute(
    mut args: RunArgs,
    redactions: &Shared,
    output: &mut Shown,
) -> Result<u8, RunError> {
    let flags = QueuedFlags {
        model: args.model.is_some(),
        sandbox: args.sandbox,
    };
    let mut prompt = Prompt::text(read_prompt(args.prompt.take())?);
    if let Some(model) = args.model.take() {
        prompt = prompt.with_model(model);
    }
    if let Some(mode) = args.checkout {
        prompt = prompt.with_checkout(mode.into());
    }
    // Running alone, the CLI still shows its open requests in the app, for the app to answer them
    // too (#138).
    // A run that owns its runtime also resumes the native subagents of its thread that a process
    // that went down left (#189, L121), and waits for them as for its own; the work of other
    // threads stays for the app.
    let mut options = Options::default()
        .with_requests_to_app(true)
        .with_descendant_subagent_recovery();
    if args.sandbox {
        options = options.with_setting(SANDBOX_SETTING, true);
    }
    let instance = Instance::from_env()?;
    let engine = if let Some(client) = app(&instance, &args).await {
        output.through_app();
        Engine::App(client)
    } else {
        let runtime = Runtime::open_with(instance, options).await?;
        redactions.set(runtime.secrets().redactions().clone());
        Engine::Own(runtime)
    };
    let mut interrupts = Interrupts::listen().map_err(RunError::Interrupts)?;
    let mut ask = Ask::new(&engine, args.json);
    let status = match drive(&engine, &args, prompt, &mut ask, &mut interrupts, output).await {
        Ok(ran) => {
            let thread = match &ran {
                Ran::Turn(outcome) => outcome.turn.thread_id,
                Ran::Queued { message, .. } => message.thread_id,
            };
            let status = shown(output, ran, flags);
            wait_auxiliary(&engine, thread, &mut ask, &mut interrupts, output).await;
            Ok(status)
        }
        Err(error) => Err(error),
    };
    drop(ask);
    if let Engine::Own(runtime) = &engine {
        close(runtime, &mut interrupts, output).await;
    }
    status
}

/// The open app of the instance, unless the run needs a runtime of its own: `--sandbox` changes
/// the settings of the process that runs the turn.
async fn app(instance: &Instance, args: &RunArgs) -> Option<Client> {
    if args.sandbox {
        return None;
    }
    Client::connect(instance).await
}

/// Fecha o runtime, com o `SessionEnd` da thread que o processo executou (I08), e mostra os avisos
/// dos hooks. Um Ctrl-C sai sem esperar os hooks.
async fn close(runtime: &Runtime, interrupts: &mut Interrupts, output: &mut Shown) {
    let notices = tokio::select! {
        notices = runtime.close() => notices,
        () = interrupts.next() => return,
    };
    for notice in notices {
        output.event(&TurnEvent::Hook(notice));
    }
}

/// Mostra o que o `trama run` fez com o prompt e devolve o código de saída. `flags` diz o que a
/// pessoa pediu que não vale para a mensagem na fila.
fn shown(output: &mut Shown, ran: Ran, flags: QueuedFlags) -> u8 {
    match ran {
        Ran::Turn(outcome) => {
            output.outcome(&outcome.turn);
            output::status(&outcome.turn.state)
        }
        Ran::Queued {
            message,
            interrupted,
        } => {
            output.queued(&message, flags);
            if interrupted {
                output::CANCELLED
            } else {
                output::COMPLETED
            }
        }
    }
}

/// Mantém o runtime local vivo até o título e o resumo terminarem, e até os subagentes nativos que
/// ele abriu entregarem o relatório e a mãe terminar o turno que o relatório abre (#184). Um
/// Ctrl-C interrompe a espera.
async fn wait_auxiliary(
    engine: &Engine,
    thread: ThreadId,
    ask: &mut Ask,
    interrupts: &mut Interrupts,
    output: &mut Shown,
) {
    let requests = async {
        match engine {
            Engine::Own(runtime) => {
                runtime.recover_subagents_of(thread);
                runtime.wait_subagents().await;
                tokio::join!(runtime.wait_titles(), runtime.wait_turn_summaries());
            }
            Engine::App(client) => client.wait_title(thread).await,
        }
    };
    tokio::pin!(requests);
    loop {
        tokio::select! {
            () = &mut requests => break,
            () = interrupts.next() => break,
            _ = ask_interrupted(&mut ask.asker) => break,
            (event, heard) = left_heard(&mut ask.left) => output.left_to_app(&event, heard),
            event = background_event(&mut ask.background) => ask.show(output, event),
        }
    }
}

/// Manda o prompt e acompanha o turno até o fim, ou até o prompt entrar na fila.
async fn drive(
    engine: &Engine,
    args: &RunArgs,
    prompt: Prompt,
    ask: &mut Ask,
    interrupts: &mut Interrupts,
    output: &mut Shown,
) -> Result<Ran, RunError> {
    let starting = start(engine, args, prompt);
    let mut cancelled = false;
    let (sent, opened) = wait_with_interrupts(starting, interrupts, output, &mut cancelled).await?;
    if let Some(opened) = opened {
        output.workspace(&opened);
    }
    let mut turn = match sent {
        Sent::Started(turn) => turn,
        Sent::Queued(message) => {
            return Ok(Ran::Queued {
                message,
                interrupted: cancelled,
            });
        }
    };
    if cancelled {
        turn.cancel();
    }
    follow(&mut turn, ask, interrupts, output, &mut cancelled).await?;
    wait_with_interrupts(
        async { Ok(Ran::Turn(turn.outcome().await?)) },
        interrupts,
        output,
        &mut cancelled,
    )
    .await
}

async fn wait_with_interrupts<T>(
    work: impl Future<Output = Result<T, RunError>>,
    interrupts: &mut Interrupts,
    output: &mut Shown,
    cancelled: &mut bool,
) -> Result<T, RunError> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            () = interrupts.next() => interrupted(cancelled, output)?,
            result = &mut work => return result,
        }
    }
}

async fn start(
    engine: &Engine,
    args: &RunArgs,
    prompt: Prompt,
) -> Result<(Sent, Option<WorkspaceNotes>), RunError> {
    let thread = match (args.thread, args.resume) {
        (Some(thread), _) => thread,
        (None, true) => last_thread(engine, args.only_here).await?,
        (None, false) => {
            let dir = extensions::current_dir()?;
            let (turn, notes) = match engine {
                Engine::Own(runtime) => {
                    runtime.start_thread_in(dir, args.only_here, prompt).await?
                }
                Engine::App(client) => client.start_thread(dir, args.only_here, prompt).await?,
            };
            return Ok((Sent::Started(turn), Some(notes)));
        }
    };
    Ok((send(engine, thread, prompt, args.now).await?, None))
}

/// Manda o prompt a uma thread que já existe; com `now`, pelo enviar agora (D16).
async fn send(
    engine: &Engine,
    thread: ThreadId,
    prompt: Prompt,
    now: bool,
) -> Result<Sent, RuntimeError> {
    match engine {
        Engine::Own(runtime) if now => runtime.send_now(thread, prompt).await,
        Engine::Own(runtime) => runtime.prompt_thread(thread, prompt).await,
        Engine::App(client) if now => client.send_now(thread, prompt).await,
        Engine::App(client) => client.prompt_thread(thread, prompt).await,
    }
}

/// A última thread do checkout do diretório atual, sem abrir workspace; num membro de um
/// workspace virtual, a da raiz dele, salvo com `only_here`.
async fn last_thread(engine: &Engine, only_here: bool) -> Result<ThreadId, RunError> {
    let dir = extensions::current_dir()?;
    let thread = match engine {
        Engine::Own(runtime) => runtime.last_thread_in(&dir, only_here).await?,
        Engine::App(client) => client.last_thread(dir.clone(), only_here).await?,
    };
    thread.ok_or(RunError::NothingToContinue(dir))
}

/// Who answers the requests of the turn: the person in the terminal, or the open app.
struct Ask {
    asker: Option<Asker>,
    left: Option<LeftToApp>,
    background: Option<Background>,
}

impl Ask {
    fn new(engine: &Engine, json: bool) -> Self {
        let asker = Asker::for_turn(json);
        let Engine::Own(runtime) = engine else {
            return Self {
                asker,
                left: None,
                background: None,
            };
        };
        let left = asker.is_none().then(|| LeftToApp::new(runtime.clone()));
        let background = Some(Background::new(runtime.clone()));
        Self {
            asker,
            left,
            background,
        }
    }

    fn show(&mut self, output: &mut Shown, event: TurnEvent) {
        match self.left.as_mut() {
            Some(left) if requests::is_request(&event) => left.leave(event),
            _ => requests::show(self.asker.as_ref(), output, event),
        }
    }
}

async fn background_event(background: &mut Option<Background>) -> TurnEvent {
    match background {
        Some(background) => background.next().await,
        None => std::future::pending().await,
    }
}

async fn ask_interrupted(asker: &mut Option<Asker>) -> requests::Request {
    match asker {
        Some(asker) => asker.interrupted().await,
        None => std::future::pending().await,
    }
}

async fn left_heard(left: &mut Option<LeftToApp>) -> (TurnEvent, bool) {
    match left {
        Some(left) => left.heard().await,
        None => std::future::pending().await,
    }
}

/// Mostra os eventos do turno, e dos que a fila abrir depois dele, até o último terminar, com os
/// pedidos do agente perguntados à pessoa quando há quem pergunte (H23), ou deixados ao app aberto
/// (#180). O primeiro Ctrl-C cancela o turno em curso; o segundo desiste de esperar o
/// cancelamento.
async fn follow(
    turn: &mut TurnHandle,
    ask: &mut Ask,
    interrupts: &mut Interrupts,
    output: &mut Shown,
    cancelled: &mut bool,
) -> Result<(), RunError> {
    loop {
        tokio::select! {
            biased;
            request = ask_interrupted(&mut ask.asker) => {
                turn.cancel();
                interrupted(cancelled, output)?;
                drop(request);
            },
            (event, heard) = left_heard(&mut ask.left) => output.left_to_app(&event, heard),
            event = background_event(&mut ask.background) => ask.show(output, event),
            () = interrupts.next() => {
                interrupted(cancelled, output)?;
                turn.cancel();
            }
            event = turn.next_event() => match event {
                Some(event) => {
                    // O turno que a fila abriu tem o seu próprio primeiro Ctrl-C.
                    if matches!(event, TurnEvent::NextTurn { .. }) {
                        *cancelled = false;
                    }
                    ask.show(output, event);
                }
                None => return Ok(()),
            },
        }
    }
}

fn interrupted(cancelled: &mut bool, output: &mut Shown) -> Result<(), RunError> {
    if *cancelled {
        return Err(RunError::Abandoned);
    }
    *cancelled = true;
    output.cancelling();
    Ok(())
}

/// O prompt do argumento ou, sem ele, do stdin; só espaços não é prompt.
fn read_prompt(prompt: Option<String>) -> Result<String, RunError> {
    let prompt = match prompt {
        Some(prompt) => prompt,
        None => io::read_to_string(io::stdin()).map_err(RunError::Stdin)?,
    };
    if prompt.trim().is_empty() {
        return Err(RunError::EmptyPrompt);
    }
    Ok(prompt)
}
