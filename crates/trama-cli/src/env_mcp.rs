//! O `trama env-mcp <thread>`, escondido: o servidor MCP `trama-env` que o agente ACP de uma
//! thread sobe pelo stdio (J37). Ele serve as tools dos ambientes do turno aberto da thread até o
//! stdin fechar; o stdout é só do protocolo, e o stderr diz por que o servidor parou.

use std::io::{self, Write};

use trama_runtime::{Instance, Runtime};

use crate::args::EnvMcpArgs;
use crate::output;

/// Serve o `trama-env` e devolve o código de saída.
pub async fn run(args: EnvMcpArgs) -> u8 {
    let served = async {
        let runtime = Runtime::open(Instance::from_env()?).await?;
        runtime.serve_environment_stdio(args.thread).await
    };
    match served.await {
        Ok(()) => output::COMPLETED,
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}
