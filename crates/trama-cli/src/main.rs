//! O `trama`, o CLI do Trama: lê os argumentos, chama o runtime e mostra os eventos (H01).
//!
//! O texto da resposta sai no stdout conforme chega; o resto vai para o stderr em linhas curtas
//! (H06). O processo sai com 0 num turno `completed`, 1 em `failed` ou num erro antes do turno,
//! 130 em `cancelled` ou no segundo Ctrl-C, 2 num erro de uso (H22) e 3 quando um hook
//! `UserPromptSubmit` recusa o prompt, que não é gravado (I24).
//!
//! Os comandos são `run`, `thread list|show`, `auth login|logout|status` (H09),
//! `settings check` (H44), `secret set|list|remove|import` (I51), `skills list`, `hooks list`,
//! `plugins list`, `mcp list|add|remove|test` (I44), `env add|list|path|remove|test|disconnect`
//! (R21) e `usage [clear]` (J23). Com `TRAMA_ASKPASS_ENVIRONMENT` no ambiente, o `trama` é o
//! askpass do `ssh` de um ambiente e só devolve a senha guardada dele (J07). O `env-mcp`,
//! escondido, é o servidor MCP `trama-env` que um agente ACP sobe pelo stdio (J37).

mod args;
mod askpass;
mod auth;
mod cache_event;
mod children;
mod env;
mod env_mcp;
mod extensions;
mod external;
mod form;
mod hooks;
mod interrupts;
mod isolation;
mod keys;
mod machine_load;
mod mcp;
mod output;
mod plugins;
mod questions;
mod redacting;
mod requests;
mod run;
mod secret;
mod settings;
mod skills;
mod terminal;
mod thread;
mod usage;
mod vault;
mod workspace;

use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;

use args::{Cli, Command};

/// O código de saída de um erro de uso.
const USAGE: u8 = 2;

fn main() -> ExitCode {
    if let Some(name) = std::env::var_os(trama_runtime::environments::ASKPASS_VAR) {
        return askpass::run(&name);
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            // A ajuda e a versão também chegam aqui, com o código 0.
            let _ = error.print();
            return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(USAGE));
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "erro: não foi possível iniciar o runtime: {error}"
            );
            return ExitCode::FAILURE;
        }
    };
    let status = runtime.block_on(dispatch(cli.command));
    // Uma tool cancelada pode continuar presa numa leitura do disco, que nada interrompe; o
    // turno já terminou, então o processo sai sem esperá-la.
    runtime.shutdown_background();
    ExitCode::from(status)
}

/// Roda o comando e devolve o código de saída.
async fn dispatch(command: Command) -> u8 {
    match command {
        Command::Run(args) => run::run(args).await,
        Command::Thread(args) => thread::run(args).await,
        Command::Auth(args) => auth::run(args).await,
        Command::Settings(args) => settings::run(args).await,
        Command::Secret(args) => vault::run(args).await,
        Command::Skills(args) => skills::run(args).await,
        Command::Hooks(args) => hooks::run(args).await,
        Command::Plugins(args) => plugins::run(args).await,
        Command::Mcp(args) => mcp::run(args).await,
        Command::Env(args) => env::run(args).await,
        Command::Usage(args) => usage::run(args).await,
        Command::Workspace(args) => workspace::run(args).await,
        Command::Checkout(args) => isolation::checkout(args).await,
        Command::EnvMcp(args) => env_mcp::run(args).await,
    }
}
