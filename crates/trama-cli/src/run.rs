//! O `trama run`: um turno numa thread nova do workspace do diretório atual (H03).
//!
//! O primeiro Ctrl-C cancela o turno, que termina `cancelled` com o parcial gravado; o segundo
//! sai na hora, sem esperar o cancelamento, e a reserva vencida encerra o turno depois (H22, H10).

use std::io;

use trama_runtime::{Instance, ModelSpec, Prompt, Runtime, RuntimeError, TurnHandle, TurnOutcome};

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
            Self::Stdin(_) | Self::CurrentDir(_) | Self::Interrupts(_) | Self::Runtime(_) => {
                output::FAILED
            }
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
    let mut interrupts = Interrupts::listen().map_err(RunError::Interrupts)?;
    let mut turn = runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await?;
    follow(&mut turn, &mut interrupts, output).await?;
    Ok(turn.outcome().await?)
}

/// Mostra os eventos do turno até ele terminar. O primeiro Ctrl-C cancela o turno; o segundo
/// desiste de esperar o cancelamento.
async fn follow(
    turn: &mut TurnHandle,
    interrupts: &mut Interrupts,
    output: &mut Output<io::Stdout, io::Stderr>,
) -> Result<(), RunError> {
    let mut cancelled = false;
    loop {
        tokio::select! {
            event = turn.next_event() => match event {
                Some(event) => output.event(&event),
                None => return Ok(()),
            },
            () = interrupts.next() => {
                if cancelled {
                    return Err(RunError::Abandoned);
                }
                cancelled = true;
                turn.cancel();
            }
        }
    }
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
