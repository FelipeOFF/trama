//! O `trama run`: um turno numa thread nova do workspace do diretório atual, ou numa thread que
//! já existe (H03).

use std::io;
use std::path::PathBuf;

use trama_runtime::{Instance, Prompt, Runtime, RuntimeError, TurnHandle, TurnOutcome};

use crate::args::RunArgs;
use crate::output::{self, Output};
use crate::requests::{self, Asker};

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
            Self::Stdin(_)
            | Self::CurrentDir(_)
            | Self::NothingToContinue(_)
            | Self::Runtime(_) => output::FAILED,
        }
    }
}

/// Roda o turno e devolve o código de saída do processo.
pub async fn run(args: RunArgs) -> u8 {
    let mut output = Output::new(io::stdout(), io::stderr(), args.json);
    match execute(args, &mut output).await {
        Ok(outcome) => {
            output.outcome(&outcome.turn);
            output::status(&outcome.turn.state)
        }
        Err(error) => {
            output.error(&error);
            error.status()
        }
    }
}

async fn execute(
    args: RunArgs,
    output: &mut Output<io::Stdout, io::Stderr>,
) -> Result<TurnOutcome, RunError> {
    let mut prompt = Prompt::text(read_prompt(args.prompt)?);
    if let Some(model) = args.model {
        prompt = prompt.with_model(model);
    }
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let mut turn = match (args.thread, args.resume) {
        (Some(thread), _) => runtime.prompt_thread(thread, prompt).await?,
        (None, true) => continue_last(&runtime, prompt).await?,
        (None, false) => {
            let dir = std::env::current_dir().map_err(RunError::CurrentDir)?;
            let opened = runtime.open_workspace(dir).await?;
            output.workspace(&opened);
            runtime
                .start_thread(opened.opened.checkout.id, prompt)
                .await?
        }
    };
    let asker = Asker::for_turn(args.json);
    while let Some(event) = turn.next_event().await {
        requests::show(asker.as_ref(), output, event);
    }
    drop(asker);
    Ok(turn.outcome().await?)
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
