//! O `trama-env` dos testes do runtime (J37): o mesmo servidor MCP dos ambientes que o
//! `trama env-mcp <thread>` do CLI serve, para o agente ACP falso subir pelo stdio. Recebe os
//! mesmos argumentos que o runtime manda no `session/new`, o subcomando escondido e a thread, e lê
//! a instância do `TRAMA_HOME` e a chave do arquivo de `TRAMA_CREDENTIALS_KEY_FILE`.
//!
//! Os binários do `trama-remote` ficam na pasta deste executável, como ao lado do `trama`.

use std::io::Write;
use std::process::ExitCode;

use trama_core::ThreadId;
use trama_runtime::environments::SERVER_SUBCOMMAND;
use trama_runtime::{Instance, Runtime};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let thread = match args.as_slice() {
        [subcommand, thread] if subcommand == SERVER_SUBCOMMAND => thread.parse::<ThreadId>(),
        _ => {
            let _ = writeln!(std::io::stderr(), "usage: {SERVER_SUBCOMMAND} <thread>");
            return ExitCode::from(2);
        }
    };
    let Ok(thread) = thread else {
        let _ = writeln!(std::io::stderr(), "invalid thread id");
        return ExitCode::from(2);
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        return ExitCode::FAILURE;
    };
    let served = runtime.block_on(async {
        let runtime = Runtime::open(Instance::from_env()?).await?;
        runtime.serve_environment_stdio(thread).await
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "trama-env: {error}");
            ExitCode::FAILURE
        }
    }
}
