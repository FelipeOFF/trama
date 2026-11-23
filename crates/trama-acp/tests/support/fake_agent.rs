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
//! O passo `call_mcp_tool` sobe, como um agente de verdade, o servidor MCP stdio que a última
//! `session/new` ou `session/resume` mandou, e o mantém vivo até o agente sair.
//!
//! Um roteiro é uma lista de passos, executados em ordem; veja [`Step`]. Depois do último, o agente
//! continua lendo e gravando até o stdin fechar, e sai com 0.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Lines, StdinLock, Stdout, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio};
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
    /// Chama a tool `tool` do servidor MCP stdio `server` da sessão, subindo o servidor na
    /// primeira chamada, e grava em `record` um JSON com o `tools/list` (`tools`) e o resultado
    /// do `tools/call` (`result`). Com `flag_hooks`, roda antes, como o Claude Code, os hooks
    /// `PreToolUse` da camada de flag do `_meta` da sessão que casam com `mcp__<server>__<tool>`.
    /// Com `session`, manda o texto do resultado ao cliente num `session/update` de tool call
    /// concluída dessa sessão.
    CallMcpTool {
        server: String,
        tool: String,
        #[serde(default)]
        arguments: Value,
        record: PathBuf,
        #[serde(default)]
        flag_hooks: bool,
        #[serde(default)]
        session: Option<String>,
    },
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
        opened: Value::Null,
        servers: BTreeMap::new(),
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
    /// Os `params` da última `session/new` ou `session/resume`.
    opened: Value,
    /// Os servidores MCP stdio que o agente subiu, pelo nome.
    servers: BTreeMap<String, McpServer>,
}

/// Um servidor MCP stdio que o agente subiu, com o próximo id de pedido.
#[derive(Debug)]
struct McpServer {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl McpServer {
    /// Sobe o servidor como a sessão o descreve e faz o `initialize`.
    fn start(described: &Value) -> std::io::Result<Self> {
        let command = described["command"]
            .as_str()
            .ok_or_else(|| std::io::Error::other("the MCP server has no command"))?;
        let mut process = Command::new(command);
        for arg in described["args"].as_array().into_iter().flatten() {
            process.arg(arg.as_str().unwrap_or_default());
        }
        for variable in described["env"].as_array().into_iter().flatten() {
            process.env(
                variable["name"].as_str().unwrap_or_default(),
                variable["value"].as_str().unwrap_or_default(),
            );
        }
        let mut child = process
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let mut server = Self {
            child,
            input: Some(input),
            output: BufReader::new(output),
            next: 0,
        };
        server.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "fake-agent", "version": "0"},
            }),
        )?;
        server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(server)
    }

    fn send(&mut self, message: &Value) -> std::io::Result<()> {
        let input = self
            .input
            .as_mut()
            .ok_or_else(|| std::io::Error::other("the MCP server input is closed"))?;
        writeln!(input, "{message}")?;
        input.flush()
    }

    /// Manda o pedido e devolve a resposta inteira, pulando o que o servidor mandar antes dela.
    fn request(&mut self, method: &str, params: Value) -> std::io::Result<Value> {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line)? == 0 {
                return Err(std::io::Error::other("the MCP server closed its output"));
            }
            let message: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            if message["id"] == id && message.get("method").is_none() {
                return Ok(message);
            }
        }
    }
}

impl Drop for McpServer {
    /// Fecha a entrada do servidor e espera ele sair sozinho, como um agente de verdade, para o
    /// servidor terminar o que faz ao sair; só um que não sai é morto.
    fn drop(&mut self) {
        drop(self.input.take());
        for _ in 0..1000 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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
            Step::CallMcpTool {
                server,
                tool,
                arguments,
                record,
                flag_hooks,
                session,
            } => {
                let called = self.call_mcp_tool(&server, &tool, &arguments, flag_hooks)?;
                std::fs::write(&record, called.to_string())?;
                if let Some(session) = session {
                    let text = called["result"]["result"]["content"][0]["text"].clone();
                    let id = format!("mcp-{tool}");
                    for update in [
                        json!({
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": id,
                            "title": format!("mcp__{server}__{tool}"),
                            "kind": "execute",
                            "status": "in_progress",
                        }),
                        json!({
                            "sessionUpdate": "tool_call_content_chunk",
                            "toolCallId": id,
                            "content": {"type": "content", "content": {"type": "text", "text": text}},
                        }),
                        json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed"}),
                    ] {
                        self.write(&json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {"sessionId": session, "update": update},
                        }))?;
                    }
                }
            }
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
        if message["method"] == "session/new" || message["method"] == "session/resume" {
            self.opened = message["params"].clone();
        }
        Ok(Some(message))
    }

    /// O `tools/list` e o resultado do `tools/call` da tool no servidor da sessão.
    fn call_mcp_tool(
        &mut self,
        server: &str,
        tool: &str,
        arguments: &Value,
        flag_hooks: bool,
    ) -> std::io::Result<Value> {
        if !self.servers.contains_key(server) {
            let described = self.opened["mcpServers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|described| described["name"] == server)
                .cloned()
                .ok_or_else(|| std::io::Error::other("the session has no such MCP server"))?;
            self.servers
                .insert(server.to_owned(), McpServer::start(&described)?);
        }
        let name = format!("mcp__{server}__{tool}");
        if flag_hooks {
            self.flag_hooks(&name, arguments)?;
        }
        let running = self
            .servers
            .get_mut(server)
            .ok_or_else(|| std::io::Error::other("the MCP server did not start"))?;
        let tools = running.request("tools/list", json!({}))?;
        let result =
            running.request("tools/call", json!({"name": tool, "arguments": arguments}))?;
        Ok(json!({"tools": tools["result"]["tools"], "result": result}))
    }

    /// Roda os hooks `PreToolUse` de comando da camada de flag da sessão que casam com a tool:
    /// um matcher vazio, `*`, `.*` ou o nome exato, como os amplos do Claude Code.
    fn flag_hooks(&self, name: &str, arguments: &Value) -> std::io::Result<()> {
        let hooks = &self.opened["_meta"]["claudeCode"]["options"]["settings"]["hooks"];
        let input = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": name,
            "tool_input": arguments,
        });
        for group in hooks["PreToolUse"].as_array().into_iter().flatten() {
            let matcher = group["matcher"].as_str().unwrap_or_default();
            if !["", "*", ".*", name].contains(&matcher) {
                continue;
            }
            for hook in group["hooks"].as_array().into_iter().flatten() {
                let Some(command) = hook["command"].as_str() else {
                    continue;
                };
                let mut child = Command::new("sh")
                    .args(["-c", command])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .spawn()?;
                if let Some(mut stdin) = child.stdin.take() {
                    writeln!(stdin, "{input}")?;
                }
                child.wait()?;
            }
        }
        Ok(())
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
