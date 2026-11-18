//! O `trama run`: um turno numa thread nova do workspace do diretório atual (H03).

use std::io;

use trama_runtime::{Instance, ModelSpec, Prompt, Runtime, RuntimeError, TurnOutcome};

use crate::args::RunArgs;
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
            Self::Stdin(_) | Self::CurrentDir(_) | Self::Runtime(_) => output::FAILED,
        }
    }
}

/// Roda o turno e devolve o código de saída do processo.
pub async fn run(args: RunArgs) -> u8 {
    let mut output = Output::new(io::stdout(), io::stderr(), args.json);
    match execute(args.prompt, args.model, &mut output).await {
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
    prompt: Option<String>,
    model: Option<ModelSpec>,
    output: &mut Output<io::Stdout, io::Stderr>,
) -> Result<TurnOutcome, RunError> {
    let mut prompt = Prompt::text(read_prompt(prompt)?);
    if let Some(model) = model {
        prompt = prompt.with_model(model);
    }
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(RunError::CurrentDir)?;
    let opened = runtime.open_workspace(dir).await?;
    output.workspace(&opened);
    let mut turn = runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await?;
    while let Some(event) = turn.next_event().await {
        output.event(&event);
    }
    Ok(turn.outcome().await?)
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
