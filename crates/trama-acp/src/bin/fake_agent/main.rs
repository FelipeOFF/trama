//! O agente ACP falso dos testes do `trama-acp` (G14).
//!
//! Fala JSON-RPC por stdio, uma mensagem por linha, seguindo um roteiro, e grava cada mensagem
//! que recebe, na ordem, numa linha do registro. Não usa o SDK do ACP: o roteiro escreve o JSON
//! que vai no fio, inclusive o que um agente real não mandaria.
//!
//! ```sh
//! trama-acp-fake-agent <diretório>
//! ```
//!
//! O diretório traz `script.json`, com um roteiro por vez que o agente sobe: o primeiro processo
//! segue o primeiro roteiro, o que sobe depois dele segue o segundo, e assim por diante. Cada
//! processo `n` grava ali `launch-<n>.json`, com o pid, o grupo, os argumentos e o ambiente com que
//! subiu, e `received-<n>.jsonl`, com o que recebeu.
//!
//! Um roteiro é uma lista de passos, executados em ordem; veja [`Step`]. Depois do último, o agente
//! continua lendo e gravando até o stdin fechar, e sai com 0.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Lines, StdinLock, Stdout, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

/// Um passo do roteiro, no JSON como `{"<passo>": <valor>}`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    /// Espera a próxima mensagem com este método. Se ela é um pedido, vira o pedido corrente, que
    /// `reply` e `fail` respondem; uma notificação não muda o pedido corrente. As mensagens de
    /// outros métodos que chegam antes são gravadas e puladas.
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
    /// Escreve este texto no stderr.
    Stderr(String),
    /// Sobe este comando como filho, sem stdio, e anota o pid dele em `spawned`.
    Spawn(Vec<String>),
    /// Espera tantos milissegundos.
    SleepMs(u64),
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
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: trama-acp-fake-agent <dir>");
        return ExitCode::from(2);
    };
    let launches: Vec<Vec<Step>> = match std::fs::read(dir.join("script.json"))
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
    {
        Ok(launches) => launches,
        Err(error) => {
            eprintln!("fake agent: bad script in {}: {error}", dir.display());
            return ExitCode::from(2);
        }
    };
    let launch = match claim_launch(&dir) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("fake agent: cannot record the launch: {error}");
            return ExitCode::from(2);
        }
    };
    let Some(steps) = launches.into_iter().nth(launch) else {
        eprintln!("fake agent: no script for launch {launch}");
        return ExitCode::from(2);
    };
    let record = dir.join(format!("received-{launch}.jsonl"));
    let record = match File::create(&record) {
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
        spawned: dir.join("spawned"),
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

/// Toma o próximo número de processo, criando `launch-<n>.json` com o que este processo recebeu
/// ao subir.
fn claim_launch(dir: &Path) -> std::io::Result<usize> {
    let pid = std::process::id();
    let pgid = rustix::process::getpgid(None)?.as_raw_pid();
    let env: serde_json::Map<String, Value> = std::env::vars_os()
        .map(|(key, value)| {
            let value = value.to_string_lossy().into_owned();
            (key.to_string_lossy().into_owned(), Value::String(value))
        })
        .collect();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let launch = json!({"pid": pid, "pgid": pgid, "args": args, "env": env});
    for n in 0.. {
        let path = dir.join(format!("launch-{n}.json"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                writeln!(file, "{launch}")?;
                return Ok(n);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("there is always a free launch number")
}

#[derive(Debug)]
struct FakeAgent {
    input: Lines<BufReader<StdinLock<'static>>>,
    output: Stdout,
    record: File,
    /// Onde `spawn` anota os pids, um por linha.
    spawned: PathBuf,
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
                    if let Some(id) = message.get("id") {
                        self.current = Some(id.clone());
                    }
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
            Step::Stderr(text) => {
                eprint!("{text}");
                None
            }
            Step::Spawn(command) => {
                let (program, args) = command
                    .split_first()
                    .expect("a criação do processo exige um programa");
                #[expect(
                    clippy::zombie_processes,
                    reason = "o filho fica no grupo do agente, para os testes verem o grupo morrer"
                )]
                let child = Command::new(program)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("agente falso: não deu para criar o processo");
                let mut spawned = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.spawned)
                    .expect("agente falso: não deu para abrir a lista de processos");
                writeln!(spawned, "{}", child.id())
                    .expect("agente falso: não deu para gravar um pid");
                None
            }
            Step::SleepMs(millis) => {
                std::thread::sleep(Duration::from_millis(millis));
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
        writeln!(self.record, "{message}").expect("agente falso: não deu para gravar o registro");
        Some(message)
    }

    fn write(&mut self, message: &Value) {
        writeln!(self.output, "{message}").expect("agente falso: não deu para escrever no stdout");
        self.output
            .flush()
            .expect("agente falso: não deu para descarregar o stdout");
    }
}
