//! A sessão JSON-RPC com o `trama-remote` (J31): uma por processo e ambiente, sobre a conexão do
//! transporte, com uma mensagem por linha na entrada e na saída. Cada pedido espera a resposta do
//! mesmo `id`, e os pedidos podem andar ao mesmo tempo.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{Mutex, oneshot};
use trama_remote_protocol::{
    CancelParams, InitializeParams, InitializeResult, JSONRPC, Request, Response, method,
};

use crate::error::Error;
use crate::install::Installed;
use crate::shell::quote;
use crate::transport::Transport;

/// Quanto do stderr da sessão a mensagem de uma sessão que fechou mostra.
const SHOWN_STDERR: usize = 2000;

type Waiting = Arc<StdMutex<HashMap<u64, oneshot::Sender<Response>>>>;

/// A sessão com o `trama-remote` de um ambiente.
#[derive(Debug)]
pub struct Session {
    name: String,
    stdin: Mutex<Option<ChildStdin>>,
    waiting: Waiting,
    next: AtomicU64,
    child: Mutex<Child>,
    stderr: Arc<StdMutex<Vec<u8>>>,
    /// Se a saída do lado de lá já fechou, ou a entrada não aceitou mais um pedido.
    closed: Arc<AtomicBool>,
}

impl Session {
    /// Abre a sessão com o `trama-remote` instalado, sobre a conexão do transporte: no SSH, pela
    /// mestra, sem um `ssh` novo por pedido.
    pub async fn open(transport: &Transport, installed: &Installed) -> Result<Self, Error> {
        let child = transport
            .spawn(&format!("exec {}", quote(&installed.path)))
            .await?;
        Self::start(transport.name(), child)
    }

    /// A sessão sobre o processo que o transporte subiu, com a entrada e a saída ligadas a ele.
    pub fn start(name: &str, mut child: Child) -> Result<Self, Error> {
        let closed = |detail: &str| Error::Session {
            name: name.to_owned(),
            detail: detail.to_owned(),
        };
        let stdin = child.stdin.take().ok_or_else(|| closed("sem a entrada"))?;
        let stdout = child.stdout.take().ok_or_else(|| closed("sem a saída"))?;
        let waiting = Waiting::default();
        let responses = Arc::clone(&waiting);
        let closed = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&closed);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(response) = serde_json::from_str::<Response>(&line) else {
                    continue;
                };
                let Some(id) = response.id.as_u64() else {
                    continue;
                };
                let sender = responses
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                if let Some(sender) = sender {
                    let _ = sender.send(response);
                }
            }
            // A saída fechou: quem ainda espera recebe o fim da sessão.
            ended.store(true, Ordering::SeqCst);
            responses
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        });
        let stderr = Arc::new(StdMutex::new(Vec::new()));
        if let Some(mut pipe) = child.stderr.take() {
            let kept = Arc::clone(&stderr);
            tokio::spawn(async move {
                let mut piece = [0; 1024];
                while let Ok(read) = pipe.read(&mut piece).await {
                    if read == 0 {
                        break;
                    }
                    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                    if kept.len() < SHOWN_STDERR {
                        kept.extend_from_slice(&piece[..read]);
                    }
                }
            });
        }
        Ok(Self {
            name: name.to_owned(),
            stdin: Mutex::new(Some(stdin)),
            waiting,
            next: AtomicU64::new(1),
            child: Mutex::new(child),
            stderr,
            closed,
        })
    }

    /// Começa a sessão com o `initialize`.
    pub async fn initialize(&self, params: &InitializeParams) -> Result<InitializeResult, Error> {
        self.request(method::INITIALIZE, params).await
    }

    /// Manda o pedido e espera a resposta dele.
    pub async fn request<R: DeserializeOwned>(
        &self,
        name: &str,
        params: impl Serialize,
    ) -> Result<R, Error> {
        self.request_until(name, params, std::future::pending())
            .await
    }

    /// Manda o pedido e espera a resposta dele. Quando `cancelled` termina antes, o pedido recebe
    /// o [`method::CANCEL`] e a espera continua pela resposta, que é a do cancelamento: o
    /// terminal devolve a saída até ali.
    pub async fn request_until<R: DeserializeOwned>(
        &self,
        name: &str,
        params: impl Serialize,
        cancelled: impl Future<Output = ()>,
    ) -> Result<R, Error> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let params =
            serde_json::to_value(params).map_err(|error| self.broken(&error.to_string()))?;
        let request = Request {
            jsonrpc: JSONRPC.to_owned(),
            id: Some(Value::from(id)),
            method: name.to_owned(),
            params: Some(params),
        };
        let mut line =
            serde_json::to_vec(&request).map_err(|error| self.broken(&error.to_string()))?;
        line.push(b'\n');
        let (sender, receiver) = oneshot::channel();
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, sender);
        let sent = {
            let mut stdin = self.stdin.lock().await;
            match stdin.as_mut() {
                Some(stdin) => stdin.write_all(&line).await.is_ok() && stdin.flush().await.is_ok(),
                None => false,
            }
        };
        if !sent {
            self.closed.store(true, Ordering::SeqCst);
            self.waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err(self.ended());
        }
        let mut receiver = receiver;
        let response = tokio::select! {
            response = &mut receiver => response,
            () = cancelled => {
                self.cancel(id).await;
                receiver.await
            }
        }
        .map_err(|_| self.ended())?;
        if let Some(error) = response.error {
            return Err(Error::Remote {
                name: self.name.clone(),
                method: name.to_owned(),
                code: error.code,
                message: error.message,
            });
        }
        serde_json::from_value(response.result.unwrap_or(Value::Null))
            .map_err(|error| self.broken(&format!("a resposta de `{name}` não se lê: {error}")))
    }

    /// Manda a notificação que cancela o pedido `id`. Uma entrada que já fechou não tem a quem
    /// avisar: a resposta que falta chega como o fim da sessão.
    async fn cancel(&self, id: u64) {
        let notification = Request {
            jsonrpc: JSONRPC.to_owned(),
            id: None,
            method: method::CANCEL.to_owned(),
            params: serde_json::to_value(CancelParams {
                id: Value::from(id),
            })
            .ok(),
        };
        let Ok(mut line) = serde_json::to_vec(&notification) else {
            return;
        };
        line.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        if let Some(stdin) = stdin.as_mut() {
            let _ = stdin.write_all(&line).await;
            let _ = stdin.flush().await;
        }
    }

    /// Se a sessão fechou: a saída do lado de lá acabou, ou a entrada não aceitou um pedido.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Encerra a sessão: o `shutdown`, a entrada fechada e o fim do processo.
    pub async fn shutdown(&self) {
        let _ = self.request::<Value>(method::SHUTDOWN, Value::Null).await;
        self.stdin.lock().await.take();
        let _ = self.child.lock().await.wait().await;
    }

    fn broken(&self, detail: &str) -> Error {
        Error::Session {
            name: self.name.clone(),
            detail: detail.to_owned(),
        }
    }

    /// O erro de uma sessão que fechou, com o que o lado de lá disse no stderr.
    fn ended(&self) -> Error {
        let stderr = self
            .stderr
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let shown = String::from_utf8_lossy(&stderr);
        let shown = shown.trim();
        self.broken(&if shown.is_empty() {
            "a conexão fechou".to_owned()
        } else {
            format!("a conexão fechou: {shown}")
        })
    }
}
