//! Os argumentos do `trama`.

use clap::{Args, Parser, Subcommand};
use trama_core::ThreadId;

/// Harness local de agentes de codificação.
#[derive(Debug, Parser)]
#[command(name = "trama", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Manda um prompt numa thread nova do workspace do diretório atual, ou numa thread que já
    /// existe, e mostra a resposta conforme ela chega.
    Run(RunArgs),
    /// Mostra as threads do workspace atual e o transcript delas.
    Thread(ThreadArgs),
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// O prompt. Sem ele, o prompt é lido do stdin.
    pub prompt: Option<String>,
    /// Manda o prompt para esta thread.
    #[arg(long, value_name = "ID", conflicts_with = "resume")]
    pub thread: Option<ThreadId>,
    /// Manda o prompt para a última thread do checkout do diretório atual.
    #[arg(long = "continue", id = "resume")]
    pub resume: bool,
    /// Imprime só o resultado no fim, em JSON: thread, turno, estado, motivo de parada ou falha
    /// e uso.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ThreadArgs {
    #[command(subcommand)]
    pub command: ThreadCommand,
}

#[derive(Debug, Subcommand)]
pub enum ThreadCommand {
    /// As threads do workspace do diretório atual, da mais recente para a mais antiga.
    List {
        /// Imprime a lista em JSON.
        #[arg(long)]
        json: bool,
    },
    /// O transcript de uma thread.
    Show {
        /// A thread.
        #[arg(value_name = "ID")]
        thread: ThreadId,
        /// Imprime o transcript em JSON.
        #[arg(long)]
        json: bool,
    },
}
