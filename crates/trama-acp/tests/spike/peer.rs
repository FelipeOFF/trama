//! Um cliente ACP mínimo em JSON-RPC por linhas, para falar com o agente real sem a API do
//! `trama-acp`, que ainda não manda servidores MCP nem um `_meta` livre (#98, #99).
//!
//! O cliente responde sozinho aos pedidos do agente: permissão com a primeira opção `allow_once`
//! (ou cancelada, sem ela), elicitation com `decline` e qualquer outro com "método desconhecido".

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;

use super::PATIENCE;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

/// O processo do agente e a conexão JSON-RPC com ele.
#[derive(Debug)]
pub struct Peer {
    child: Child,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
    notifications: Arc<Mutex<Vec<Value>>>,
    next: u64,
}

impl Peer {
    /// Sobe `program` com exatamente este ambiente, no seu próprio grupo de processos.
    pub fn spawn(
        program: &Path,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: &Path,
    ) -> Self {
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(env)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap_or_else(|error| panic!("o agente não subiu ({}): {error}", program.display()));
        let stdin = Arc::new(tokio::sync::Mutex::new(child.stdin.take().unwrap()));
        let stdout = child.stdout.take().unwrap();
        let pending: Pending = Arc::default();
        let notifications: Arc<Mutex<Vec<Value>>> = Arc::default();
        tokio::spawn(read(
            BufReader::new(stdout),
            Arc::clone(&stdin),
            Arc::clone(&pending),
            Arc::clone(&notifications),
        ));
        Self {
            child,
            stdin,
            pending,
            notifications,
            next: 0,
        }
    }

    /// Manda o pedido e devolve a resposta inteira (`result` ou `error`).
    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        write(&self.stdin, &line).await;
        tokio::time::timeout(PATIENCE, receiver)
            .await
            .unwrap_or_else(|_| panic!("o agente não respondeu `{method}` a tempo"))
            .unwrap_or_else(|_| panic!("o agente fechou a conexão antes de responder `{method}`"))
    }

    /// Como [`Peer::request`], e falha o teste se a resposta é um erro.
    pub async fn ok(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params).await;
        assert!(
            response.get("error").is_none(),
            "`{method}` falhou: {response}"
        );
        response["result"].clone()
    }

    /// As notificações do agente até aqui.
    pub fn notifications(&self) -> Vec<Value> {
        self.notifications.lock().unwrap().clone()
    }

    /// Espera uma notificação que satisfaça `found`, por no máximo `patience`. Diz se veio.
    pub async fn wait_for(
        &self,
        patience: Duration,
        found: impl Fn(&Value) -> bool + Send + Sync,
    ) -> bool {
        tokio::time::timeout(patience, async {
            loop {
                if self.notifications.lock().unwrap().iter().any(&found) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .is_ok()
    }

    /// No v2 do Claude Agent, espera a sessão voltar a `idle` depois de um prompt.
    pub async fn wait_idle(&self, patience: Duration) -> bool {
        self.wait_for(patience, |message| {
            message["params"]["update"]["sessionUpdate"] == "state_update"
                && message["params"]["update"]["state"] == "idle"
        })
        .await
    }

    /// Fecha a entrada do agente, espera um pouco e mata o grupo de processos inteiro.
    pub async fn close(mut self) {
        let _ = self.stdin.lock().await.shutdown().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
        if let Some(pid) = self.child.id()
            && let Some(pid) = i32::try_from(pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = self.child.kill().await;
    }
}

async fn write(stdin: &tokio::sync::Mutex<ChildStdin>, message: &Value) {
    let mut line = message.to_string();
    line.push('\n');
    let mut stdin = stdin.lock().await;
    let _ = stdin.write_all(line.as_bytes()).await;
    let _ = stdin.flush().await;
    drop(stdin);
}

async fn read(
    stdout: BufReader<tokio::process::ChildStdout>,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
    notifications: Arc<Mutex<Vec<Value>>>,
) {
    let mut lines = stdout.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("method").is_some() && message.get("id").is_some() {
            write(&stdin, &answer(&message)).await;
        } else if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let sender = pending.lock().unwrap().remove(&id);
            if let Some(sender) = sender {
                let _ = sender.send(message);
            }
        } else {
            notifications.lock().unwrap().push(message);
        }
    }
}

/// A resposta do cliente a um pedido do agente.
fn answer(request: &Value) -> Value {
    let method = request["method"].as_str().unwrap_or_default();
    let id = request["id"].clone();
    if method.contains("permission") {
        let allow = request["params"]["options"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|option| option["kind"] == "allow_once")
            .and_then(|option| option["optionId"].as_str());
        let outcome = allow.map_or_else(
            || json!({"outcome": "cancelled"}),
            |option| json!({"outcome": "selected", "optionId": option}),
        );
        return json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}});
    }
    if method.contains("elicitation") {
        return json!({"jsonrpc": "2.0", "id": id, "result": {"action": "decline"}});
    }
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported by the spike client"}})
}
