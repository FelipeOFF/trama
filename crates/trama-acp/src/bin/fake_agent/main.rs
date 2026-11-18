//! O agente ACP falso dos testes do `trama-acp` (G14).
//!
//! Fala JSON-RPC por stdio, uma mensagem por linha, seguindo um roteiro, e grava cada mensagem
//! que recebe, na ordem, numa linha do registro. Não usa o SDK do ACP: o roteiro escreve o JSON
//! que vai no fio, inclusive o que um agente real não mandaria.
//!
//! ```sh
//! trama-acp-fake-agent <roteiro.json> <registro.jsonl>
//! ```
//!
//! O roteiro é uma lista de passos, executados em ordem; veja [`Step`]. Depois do último, o agente
//! continua lendo e gravando até o stdin fechar, e sai com 0.
//!
//! Para um agente que sobe mais de uma vez, como depois do login, o roteiro é uma lista de
//! listas: cada subida segue a próxima, contada num arquivo ao lado do roteiro, e todas gravam
//! no mesmo registro, uma depois da outra.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Lines, StdinLock, Stdout, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::Deserialize;
use serde_json::{Value, json};

/// Um passo do roteiro, no JSON como `{"<passo>": <valor>}`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    /// Espera a próxima mensagem com este método. Se ela é um pedido, vira o pedido corrente, que
    /// `reply` e `fail` respondem. As mensagens de outros métodos que chegam antes são gravadas e
    /// puladas.
    Expect(String),
    /// Responde ao pedido corrente com este `result`.
    Reply(Value),
    /// Responde ao pedido corrente com um erro JSON-RPC.
    Fail {
        code: i64,
        message: String,
        #[serde(default)]
        data: Option<Value>,
    },
    /// Manda uma notificação ao cliente, como `session/update`.
    Notify { method: String, params: Value },
    /// Manda um pedido ao cliente, como `session/request_permission`, sem esperar a resposta.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// Espera a resposta do cliente ao pedido com este id. As mensagens que chegam antes são
    /// gravadas e puladas.
    Response(Value),
    /// Sai na hora com este código, sem responder nada, como um processo que morre.
    Exit(u8),
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(script), Some(record)) = (args.next(), args.next()) else {
        eprintln!("usage: trama-acp-fake-agent <script.json> <record.jsonl>");
        return ExitCode::from(2);
    };
    let steps: Vec<Step> = match std::fs::read(&script)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())
        })
        .and_then(|steps| launch(steps, &script.with_extension("launches")))
        .and_then(|steps| serde_json::from_value(steps).map_err(|error| error.to_string()))
    {
        Ok(steps) => steps,
        Err(error) => {
            eprintln!("fake agent: bad script {}: {error}", script.display());
            return ExitCode::from(2);
        }
    };
    let record = match OpenOptions::new().create(true).append(true).open(&record) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("fake agent: cannot create {}: {error}", record.display());
            return ExitCode::from(2);
        }
    };
    let mut agent = FakeAgent {
        input: BufReader::new(std::io::stdin().lock()).lines(),
        output: std::io::stdout(),
        record,
        current: None,
    };
    for step in steps {
        if let Some(code) = agent.run(step) {
            return code;
        }
    }
    while agent.read().is_some() {}
    ExitCode::SUCCESS
}

/// Os passos desta subida: o roteiro inteiro, ou a lista da vez num roteiro de várias subidas,
/// contadas em `launches`.
fn launch(script: Value, launches: &Path) -> Result<Value, String> {
    let Value::Array(steps) = script else {
        return Ok(script);
    };
    if !steps.first().is_some_and(Value::is_array) {
        return Ok(Value::Array(steps));
    }
    let count: usize = std::fs::read_to_string(launches)
        .ok()
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or(0);
    std::fs::write(launches, (count + 1).to_string()).map_err(|error| error.to_string())?;
    steps
        .into_iter()
        .nth(count)
        .ok_or_else(|| format!("the script has no launch {}", count + 1))
}

#[derive(Debug)]
struct FakeAgent {
    input: Lines<BufReader<StdinLock<'static>>>,
    output: Stdout,
    record: File,
    /// O id do pedido que `reply` e `fail` respondem.
    current: Option<Value>,
}

impl FakeAgent {
    /// Executa um passo; devolve o código de saída quando o processo deve parar.
    fn run(&mut self, step: Step) -> Option<ExitCode> {
        match step {
            Step::Expect(method) => loop {
                let Some(message) = self.read() else {
                    eprintln!("fake agent: stdin closed while expecting {method}");
                    return Some(ExitCode::FAILURE);
                };
                if message["method"] == method.as_str() {
                    self.current = message.get("id").cloned();
                    break None;
                }
            },
            Step::Reply(result) => {
                let id = self.current.take();
                self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
                None
            }
            Step::Fail {
                code,
                message,
                data,
            } => {
                let id = self.current.take();
                let mut error = json!({"code": code, "message": message});
                if let Some(data) = data {
                    error["data"] = data;
                }
                self.write(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
                None
            }
            Step::Notify { method, params } => {
                self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
                None
            }
            Step::Request { id, method, params } => {
                self.write(
                    &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
                );
                None
            }
            Step::Response(id) => loop {
                let Some(message) = self.read() else {
                    eprintln!("fake agent: stdin closed while expecting the response to {id}");
                    return Some(ExitCode::FAILURE);
                };
                if message.get("method").is_none() && message["id"] == id {
                    break None;
                }
            },
            Step::Exit(code) => Some(ExitCode::from(code)),
        }
    }

    /// A próxima mensagem do cliente, já gravada no registro; `None` quando o stdin fecha.
    fn read(&mut self) -> Option<Value> {
        let line = self.input.next()?.ok()?;
        let message: Value = serde_json::from_str(&line).unwrap_or(Value::String(line));
        writeln!(self.record, "{message}").expect("fake agent: cannot write the record");
        Some(message)
    }

    fn write(&mut self, message: &Value) {
        writeln!(self.output, "{message}").expect("fake agent: cannot write to stdout");
        self.output
            .flush()
            .expect("fake agent: cannot flush stdout");
    }
}
