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

use std::collections::BTreeMap;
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
    /// Guarda o id corrente para responder depois de outros pedidos chegarem.
    SaveRequest(String),
    ReplySaved {
        name: String,
        result: Value,
    },
    /// Responde ao pedido corrente com um erro JSON-RPC.
    Fail {
        code: i64,
        message: String,
        #[serde(default)]
        data: Option<Value>,
    },
    /// Manda uma notificação ao cliente, como `session/update`.
    Notify {
        method: String,
        params: Value,
    },
    /// Escreve este texto no stderr.
    Stderr(String),
    /// Sobe este comando como filho, sem stdio, e anota o pid dele em `spawned`.
    Spawn(Vec<String>),
    /// Como `spawn`, com o stdout e o stderr do agente: o filho segura a saída do agente depois
    /// de ele sair.
    SpawnHoldingOutput(Vec<String>),
    WriteFile {
        path: PathBuf,
        content: String,
    },
    /// Copia para `to` o arquivo que a variável de ambiente `var` aponta, como ele está agora. Sem
    /// a variável ou sem o arquivo, não copia nada.
    CopyEnvFile {
        var: String,
        to: PathBuf,
    },
    /// Espera tantos milissegundos.
    SleepMs(u64),
    /// Espera o teste liberar esta etapa criando o arquivo.
    WaitForFile(PathBuf),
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
    /// Segue os passos de `then` se o processo subiu com o argumento `arg`, senão os de
    /// `otherwise`, como um agente que muda o que anuncia por uma flag.
    IfArg {
        arg: String,
        then: Vec<Self>,
        #[serde(default)]
        otherwise: Vec<Self>,
    },
}

fn main() -> ExitCode {
    match execute() {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "fake agent: {error}");
            ExitCode::from(2)
        }
    }
}

fn execute() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let dir = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: trama-acp-fake-agent <dir>")?;
    let launches: Vec<Vec<Step>> =
        serde_json::from_slice(&std::fs::read(dir.join("script.json"))?)?;
    let launch = claim_launch(&dir)?;
    let steps = launches
        .into_iter()
        .nth(launch)
        .ok_or_else(|| format!("no script for launch {launch}"))?;
    let record = File::create(dir.join(format!("received-{launch}.jsonl")))?;
    let mut agent = FakeAgent {
        input: BufReader::new(std::io::stdin().lock()).lines(),
        output: std::io::stdout(),
        record,
        spawned: dir.join("spawned"),
        current: None,
        saved: BTreeMap::new(),
    };
    for step in steps {
        if let Some(code) = agent.run(step)? {
            return Ok(code);
        }
    }
    while agent.read()?.is_some() {}
    Ok(ExitCode::SUCCESS)
}

/// Toma o próximo número de processo, criando `launch-<n>.json` com o que este processo recebeu
/// ao subir. O número sai de `launch-<n>.claim`, e o registro é gravado com outro nome e
/// renomeado: o teste que lê `launch-<n>.json` nunca o acha pela metade.
fn claim_launch(dir: &Path) -> std::io::Result<usize> {
    let pid = std::process::id();
    let pgid = rustix::process::getpgid(None)?.as_raw_pid();
    let env: serde_json::Map<String, Value> = std::env::vars_os()
        // O runtime de cobertura injeta esta marca depois de o processo iniciar.
        .filter(|(key, _)| key != "__LLVM_PROFILE_RT_INIT_ONCE")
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
        let claim = dir.join(format!("launch-{n}.claim"));
        match OpenOptions::new().write(true).create_new(true).open(&claim) {
            Ok(_) => {
                let partial = dir.join(format!("launch-{n}.partial"));
                std::fs::write(&partial, format!("{launch}\n"))?;
                std::fs::rename(partial, dir.join(format!("launch-{n}.json")))?;
                return Ok(n);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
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
    saved: BTreeMap<String, Value>,
}

impl FakeAgent {
    /// Executa um passo; devolve o código de saída quando o processo deve parar.
    fn run(&mut self, step: Step) -> std::io::Result<Option<ExitCode>> {
        match step {
            Step::Expect(method) => return self.expect(&method),
            Step::SaveRequest(name) => {
                let id = self
                    .current
                    .take()
                    .ok_or_else(|| std::io::Error::other("no current request to save"))?;
                self.saved.insert(name, id);
            }
            Step::ReplySaved { name, result } => {
                let id = self
                    .saved
                    .remove(&name)
                    .ok_or_else(|| std::io::Error::other("unknown saved request"))?;
                self.write(&json!({"jsonrpc":"2.0", "id":id, "result":result}))?;
            }
            Step::Reply(result) => {
                let id = self.current.take();
                self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}))?;
            }
            Step::Fail {
                code,
                message,
                data,
            } => return self.fail(code, message, data),
            Step::Notify { method, params } => {
                self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}))?;
            }
            Step::Stderr(text) => std::io::stderr().write_all(text.as_bytes())?,
            Step::Spawn(command) => return self.spawn(&command, false).map(|()| None),
            Step::SpawnHoldingOutput(command) => return self.spawn(&command, true).map(|()| None),
            Step::WriteFile { path, content } => std::fs::write(path, content)?,
            Step::CopyEnvFile { var, to } => copy_env_file(&var, &to)?,
            Step::SleepMs(millis) => std::thread::sleep(Duration::from_millis(millis)),
            Step::WaitForFile(path) => wait_for_file(&path)?,
            Step::Request { id, method, params } => {
                self.write(
                    &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
                )?;
            }
            Step::Response(id) => return self.response(&id),
            Step::Exit(code) => return Ok(Some(ExitCode::from(code))),
            Step::IfArg {
                arg,
                then,
                otherwise,
            } => {
                let launched_with = std::env::args_os().skip(2).any(|given| given == *arg);
                for step in if launched_with { then } else { otherwise } {
                    if let Some(code) = self.run(step)? {
                        return Ok(Some(code));
                    }
                }
            }
        }
        Ok(None)
    }

    fn fail(
        &mut self,
        code: i64,
        message: String,
        data: Option<Value>,
    ) -> std::io::Result<Option<ExitCode>> {
        let id = self.current.take();
        let mut error = json!({"code": code, "message": message});
        if let Some(data) = data {
            error["data"] = data;
        }
        self.write(&json!({"jsonrpc": "2.0", "id": id, "error": error}))?;
        Ok(None)
    }

    fn expect(&mut self, method: &str) -> std::io::Result<Option<ExitCode>> {
        loop {
            let Some(message) = self.read()? else {
                writeln!(
                    std::io::stderr(),
                    "fake agent: stdin closed while expecting {method}"
                )?;
                return Ok(Some(ExitCode::FAILURE));
            };
            if message["method"] == method {
                if let Some(id) = message.get("id") {
                    self.current = Some(id.clone());
                }
                return Ok(None);
            }
        }
    }

    fn response(&mut self, id: &Value) -> std::io::Result<Option<ExitCode>> {
        loop {
            let Some(message) = self.read()? else {
                writeln!(
                    std::io::stderr(),
                    "fake agent: stdin closed while expecting the response to {id}"
                )?;
                return Ok(Some(ExitCode::FAILURE));
            };
            if message.get("method").is_none() && message["id"] == *id {
                return Ok(None);
            }
        }
    }

    fn spawn(&self, command: &[String], holding_output: bool) -> std::io::Result<()> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| std::io::Error::other("spawn requires a program"))?;
        let output = || {
            if holding_output {
                Stdio::inherit()
            } else {
                Stdio::null()
            }
        };
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(output())
            .stderr(output())
            .spawn()?;
        let mut spawned = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.spawned)?;
        writeln!(spawned, "{}", child.id())
    }

    /// A próxima mensagem do cliente, já gravada; `None` quando o stdin fecha.
    fn read(&mut self) -> std::io::Result<Option<Value>> {
        let Some(line) = self.input.next().transpose()? else {
            return Ok(None);
        };
        let message: Value = serde_json::from_str(&line).unwrap_or(Value::String(line));
        writeln!(self.record, "{message}")?;
        Ok(Some(message))
    }

    fn write(&mut self, message: &Value) -> std::io::Result<()> {
        writeln!(self.output, "{message}")?;
        self.output.flush()
    }
}

fn copy_env_file(var: &str, to: &Path) -> std::io::Result<()> {
    let Some(from) = std::env::var_os(var) else {
        return Ok(());
    };
    match std::fs::copy(from, to) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn wait_for_file(path: &Path) -> std::io::Result<()> {
    while !path.exists() {
        if !path.parent().is_some_and(Path::is_dir) {
            return Err(std::io::Error::other(
                "fake agent: synchronization directory disappeared",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
