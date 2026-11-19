//! O `trama run`: um turno numa thread nova do workspace do diretório atual, ou numa thread que
//! já existe (H03).
//!
//! O primeiro Ctrl-C cancela o turno, que termina `cancelled` com o parcial gravado; o segundo
//! sai na hora, sem esperar o cancelamento, e a reserva vencida encerra o turno depois (H22, H10).
//!
//! Depois de mostrar o desfecho do turno, o processo espera o pedido do título da thread, que roda
//! em paralelo com o turno (H19). Um Ctrl-C durante essa espera sai na hora, com o código do turno.

use std::future::Future;
use std::io;
use std::path::PathBuf;

use trama_core::ThreadId;
use trama_runtime::{
    Instance, Prompt, Runtime, RuntimeError, TurnHandle, TurnOutcome, WorkspaceOpened,
};

use crate::args::RunArgs;
use crate::interrupts::Interrupts;
use crate::output::{self, Output};

/// Por que o `trama run` parou antes do fim do turno.
#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error("o prompt está vazio: passe o prompt como argumento ou pelo stdin")]
    EmptyPrompt,
    #[error("não foi possível ler o prompt do stdin: {0}")]
    Stdin(io::Error),
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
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
    /// valem são erros de uso.
    const fn status(&self) -> u8 {
        match self {
            Self::EmptyPrompt => output::USAGE,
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

/// Roda o turno e devolve o código de saída do processo.
pub async fn run(args: RunArgs) -> u8 {
    let mut output = Output::new(io::stdout(), io::stderr(), args.json);
    match execute(args, &mut output).await {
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

/// Roda o turno, mostra o desfecho e espera o título da thread; devolve o código de saída do
/// desfecho.
async fn execute(
    args: RunArgs,
    output: &mut Output<io::Stdout, io::Stderr>,
) -> Result<u8, RunError> {
    let mut prompt = Prompt::text(read_prompt(args.prompt)?);
    if let Some(model) = args.model {
        prompt = prompt.with_model(model);
    }
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let mut interrupts = Interrupts::listen().map_err(RunError::Interrupts)?;
    let outcome = drive(
        &runtime,
        (args.thread, args.resume),
        prompt,
        &mut interrupts,
        output,
    )
    .await?;
    output.outcome(&outcome.turn);
    wait_titles(&runtime, &mut interrupts).await;
    Ok(output::status(&outcome.turn.state))
}

/// Espera o pedido do título da thread, que corre em paralelo com o turno (H19). Um Ctrl-C para a
/// espera, e o processo sai com o código do turno.
async fn wait_titles(runtime: &Runtime, interrupts: &mut Interrupts) {
    tokio::select! {
        () = runtime.wait_titles() => {}
        () = interrupts.next() => {}
    }
}

/// Manda o prompt e acompanha o turno até o fim.
async fn drive(
    runtime: &Runtime,
    (thread, resume): (Option<ThreadId>, bool),
    prompt: Prompt,
    interrupts: &mut Interrupts,
    output: &mut Output<io::Stdout, io::Stderr>,
) -> Result<TurnOutcome, RunError> {
    let starting = start(runtime, thread, resume, prompt);
    let mut cancelled = false;
    let (mut turn, opened) =
        wait_with_interrupts(starting, interrupts, output, &mut cancelled).await?;
    if let Some(opened) = opened {
        output.workspace(&opened);
    }
    if cancelled {
        turn.cancel();
    }
    follow(&mut turn, interrupts, output, &mut cancelled).await?;
    wait_with_interrupts(
        async { Ok(turn.outcome().await?) },
        interrupts,
        output,
        &mut cancelled,
    )
    .await
}

async fn wait_with_interrupts<T>(
    work: impl Future<Output = Result<T, RunError>>,
    interrupts: &mut Interrupts,
    output: &mut Output<io::Stdout, io::Stderr>,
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
    runtime: &Runtime,
    thread: Option<ThreadId>,
    resume: bool,
    prompt: Prompt,
) -> Result<(TurnHandle, Option<WorkspaceOpened>), RunError> {
    Ok(match (thread, resume) {
        (Some(thread), _) => (runtime.prompt_thread(thread, prompt).await?, None),
        (None, true) => (continue_last(runtime, prompt).await?, None),
        (None, false) => {
            let dir = std::env::current_dir().map_err(RunError::CurrentDir)?;
            let opened = runtime.open_workspace(dir).await?;
            let turn = runtime
                .start_thread(opened.opened.checkout.id, prompt)
                .await?;
            (turn, Some(opened))
        }
    })
}

/// Manda o prompt para a última thread do checkout do diretório atual, sem abrir workspace.
async fn continue_last(runtime: &Runtime, prompt: Prompt) -> Result<TurnHandle, RunError> {
    let dir = std::env::current_dir().map_err(RunError::CurrentDir)?;
    let Some(opened) = runtime.existing_workspace(&dir).await? else {
        return Err(RunError::NothingToContinue(dir));
    };
    let Some(thread) = runtime.last_thread(&opened.checkout).await? else {
        return Err(RunError::NothingToContinue(dir));
    };
    Ok(runtime.prompt_thread(thread.id, prompt).await?)
}

/// Mostra os eventos do turno até ele terminar. O primeiro Ctrl-C cancela o turno; o segundo
/// desiste de esperar o cancelamento.
async fn follow(
    turn: &mut TurnHandle,
    interrupts: &mut Interrupts,
    output: &mut Output<io::Stdout, io::Stderr>,
    cancelled: &mut bool,
) -> Result<(), RunError> {
    loop {
        tokio::select! {
            event = turn.next_event() => match event {
                Some(event) => output.event(&event),
                None => return Ok(()),
            },
            () = interrupts.next() => {
                interrupted(cancelled, output)?;
                turn.cancel();
            }
        }
    }
}

fn interrupted(
    cancelled: &mut bool,
    output: &mut Output<io::Stdout, io::Stderr>,
) -> Result<(), RunError> {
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
