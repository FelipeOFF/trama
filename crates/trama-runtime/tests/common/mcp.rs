//! O servidor MCP falso do `trama-mcp` visto dos testes do runtime: o roteiro de cada servidor, a
//! entrada que o declara nas settings e o que ele recebeu.
//!
//! O binário `trama-mcp-fake-server` é compilado pelo `cargo test --workspace` ao lado dos testes.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::PATIENCE;

/// O binário do servidor falso, na pasta dos binários do teste.
pub fn binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe
        .parent()
        .and_then(|deps| deps.parent())
        .unwrap()
        .join("trama-mcp-fake-server");
    assert!(
        path.is_file(),
        "o servidor MCP falso não está em {}: rode os testes com --workspace",
        path.display()
    );
    path
}

/// Onde o servidor falso grava o perfil de cobertura: na pasta dele, longe dos que entram na
/// junção. Ele é código de teste e fica fora da medição, e um servidor morto no meio da saída
/// deixaria um perfil pela metade, que impede a junção dos perfis.
pub fn profile(dir: &Path) -> PathBuf {
    dir.join("profile-%p.profraw")
}

/// Um servidor MCP falso: a pasta do roteiro e do que ele gravou.
#[derive(Debug)]
pub struct FakeServer {
    dir: TempDir,
    script: Value,
}

impl FakeServer {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            script: json!({"tools": []}),
        }
    }

    /// Acrescenta uma tool com este nome, descrição e schema, que devolve os argumentos.
    pub fn tool(self, name: &str, description: &str, input_schema: Value) -> Self {
        self.scripted(json!({
            "name": name,
            "description": description,
            "input_schema": input_schema,
        }))
    }

    /// Acrescenta uma tool que devolve este `CallToolResult`.
    pub fn tool_returning(self, name: &str, result: Value) -> Self {
        self.scripted(json!({"name": name, "reply": {"result": result}}))
    }

    /// Acrescenta uma tool com esta resposta do roteiro (`sleep_ms`, `progress_every_ms`,
    /// `exit`, `fail`, `result`).
    pub fn tool_replying(self, name: &str, reply: Value) -> Self {
        self.scripted(json!({"name": name, "reply": reply}))
    }

    pub fn scripted(mut self, tool: Value) -> Self {
        self.script["tools"].as_array_mut().unwrap().push(tool);
        self
    }

    /// Acrescenta um resource de texto, e com ele a capability `resources`.
    pub fn resource(self, uri: &str, mime_type: &str, text: &str) -> Self {
        let name = uri.rsplit('/').next().unwrap_or(uri);
        self.listed(json!({"uri": uri, "name": name, "mime_type": mime_type, "text": text}))
    }

    /// Acrescenta um resource com este roteiro (`uri`, `name`, `description`, `mime_type`,
    /// `text`, `blob`).
    pub fn listed(mut self, resource: Value) -> Self {
        self.offers_resources();
        self.script["resources"]
            .as_array_mut()
            .unwrap()
            .push(resource);
        self
    }

    /// Acrescenta um prompt com este roteiro (`name`, `description`, `arguments`, `messages`), e
    /// com ele a capability `prompts`.
    pub fn prompt(mut self, prompt: Value) -> Self {
        let prompts = self
            .script
            .as_object_mut()
            .unwrap()
            .entry("prompts")
            .or_insert_with(|| json!([]));
        prompts.as_array_mut().unwrap().push(prompt);
        self
    }

    /// Os prompts que o servidor devolveu, com o nome e os argumentos de cada pedido.
    pub fn prompts(&self) -> Vec<Value> {
        self.recorded("prompts.jsonl")
    }

    /// O servidor é da era do `initialize`, sem a revisão 2026-07-28 do protocolo.
    pub fn legacy(mut self) -> Self {
        self.script["legacy"] = json!(true);
        self
    }

    /// O que o servidor recebeu de cada pergunta à pessoa: a resposta e a capability de
    /// elicitation que o cliente declarou.
    pub fn elicitations(&self) -> Vec<Value> {
        self.recorded("elicitations.jsonl")
    }

    /// Declara a capability `resources`, ainda sem nenhum resource.
    pub fn without_resources(mut self) -> Self {
        self.offers_resources();
        self
    }

    fn offers_resources(&mut self) {
        if self.script.get("resources").is_none() {
            self.script["resources"] = json!([]);
        }
    }

    /// O servidor só responde depois que [`FakeServer::open_gate`] cria o arquivo.
    pub fn gated(mut self) -> Self {
        self.script["gate"] = json!(self.gate());
        self
    }

    /// A listagem das tools espera tantos milissegundos.
    pub fn slow_listing(mut self, millis: u64) -> Self {
        self.script["list_sleep_ms"] = json!(millis);
        self
    }

    /// O servidor sai com este código logo ao subir.
    pub fn exiting_at_start(mut self, code: u8) -> Self {
        self.script["exit_at_start"] = json!(code);
        self
    }

    fn gate(&self) -> PathBuf {
        self.dir.path().join("gate")
    }

    pub fn open_gate(&self) {
        fs::write(self.gate(), "").unwrap();
    }

    /// Fecha o portão: um processo que já passou dele segue, e o que subir depois espera.
    pub fn close_gate(&self) {
        fs::remove_file(self.gate()).unwrap();
    }

    /// A entrada de `mcp.servers` que sobe este servidor.
    pub fn entry(&self) -> Value {
        fs::write(self.dir.path().join("server.json"), self.script.to_string()).unwrap();
        json!({
            "command": binary(),
            "args": [self.dir.path()],
            "env": {"LLVM_PROFILE_FILE": profile(self.dir.path())},
        })
    }

    /// Os processos que subiram, cada um com o pid, o cwd, os argumentos e o ambiente.
    pub fn launches(&self) -> Vec<Value> {
        let mut launches: Vec<Value> = fs::read_dir(self.dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("launch-"))
            .map(|entry| serde_json::from_slice(&fs::read(entry.path()).unwrap()).unwrap())
            .collect();
        launches.sort_by_key(|launch| launch["pid"].as_u64());
        launches
    }

    /// Espera o servidor ter subido `count` vezes e devolve os processos.
    pub fn wait_launches(&self, count: usize) -> Vec<Value> {
        let started = Instant::now();
        loop {
            let launches = self.launches();
            if launches.len() >= count {
                return launches;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "o servidor subiu {} vezes, não {count}",
                launches.len()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// As chamadas que o servidor recebeu, com o nome e os argumentos.
    pub fn calls(&self) -> Vec<Value> {
        self.recorded("calls.jsonl")
    }

    /// Os resources que o servidor leu, com o URI de cada leitura.
    pub fn reads(&self) -> Vec<Value> {
        self.recorded("reads.jsonl")
    }

    /// As linhas completas: uma linha sem o fim ainda está sendo gravada pelo servidor.
    fn recorded(&self, file: &str) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join(file))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// Grava as settings da instância.
pub fn instance_settings(instance: &Path, settings: &Value) {
    fs::create_dir_all(instance).unwrap();
    fs::write(instance.join("settings.json"), settings.to_string()).unwrap();
}

/// Se o processo ainda roda: um zumbi conta como morto.
pub fn alive(pid: u64) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&output.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Espera o processo morrer.
pub fn wait_death(pid: u64) {
    let started = Instant::now();
    while alive(pid) {
        assert!(
            started.elapsed() < PATIENCE,
            "o processo {pid} do servidor MCP continua vivo"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Um servidor MCP falso por Streamable HTTP no ar, em `127.0.0.1`, que sai quando o valor é
/// largado.
#[derive(Debug)]
pub struct HttpFakeServer {
    dir: TempDir,
    /// O endereço do servidor.
    pub url: String,
    process: std::process::Child,
}

impl HttpFakeServer {
    /// Sobe o servidor com o roteiro dado e espera ele escutar.
    pub fn start(script: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("server.json"), script.to_string()).unwrap();
        let process = std::process::Command::new(binary())
            .arg("--http")
            .arg(dir.path())
            .env("LLVM_PROFILE_FILE", profile(dir.path()))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let started = Instant::now();
        let port = loop {
            if let Ok(port) = fs::read_to_string(dir.path().join("port")) {
                break port.trim().to_owned();
            }
            assert!(
                started.elapsed() < PATIENCE,
                "o servidor MCP falso por HTTP não passou a escutar"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        Self {
            dir,
            url: format!("http://127.0.0.1:{port}/mcp"),
            process,
        }
    }

    /// Os requests HTTP que o servidor recebeu, cada um com o método e os headers.
    pub fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join("requests.jsonl"))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

impl Drop for HttpFakeServer {
    /// Fecha o stdin e espera o servidor sair sozinho: morto no meio da saída, ele deixaria pela
    /// metade o perfil da medição de cobertura.
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let started = Instant::now();
        while matches!(self.process.try_wait(), Ok(None)) && started.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
