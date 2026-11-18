//! Os argumentos do `trama`.

use clap::{Args, Parser, Subcommand};
use trama_runtime::ModelSpec;

/// Harness local de agentes de codificação.
#[derive(Debug, Parser)]
#[command(name = "trama", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Manda um prompt numa thread nova do workspace do diretório atual e mostra a resposta
    /// conforme ela chega.
    Run(RunArgs),
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// O prompt. Sem ele, o prompt é lido do stdin.
    pub prompt: Option<String>,
    /// O modelo do turno, `provider/model-id[effort=LEVEL]`, que fica sendo o da thread. Sem ele,
    /// vale o da setting `model` e, sem ela, o padrão do primeiro provider com credencial. No
    /// Claude Agent, `claude-agent/<modelo>` usa um dos modelos que o agente oferece.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub model: Option<ModelSpec>,
    /// Imprime só o resultado no fim, em JSON: thread, turno, estado, motivo de parada ou falha
    /// e uso.
    #[arg(long)]
    pub json: bool,
}
