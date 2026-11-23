//! O laço do cliente: lê uma mensagem por linha da entrada, atende cada pedido numa tarefa própria,
//! para um cancelamento chegar a um comando que ainda roda, e escreve as respostas na saída, uma
//! por linha, na ordem em que ficam prontas.
//!
//! Quando a entrada fecha, ou depois do `shutdown`, as tarefas que ainda rodam são abandonadas, e
//! o terminal de cada uma mata o grupo de processos do comando ao ser largado.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use trama_remote_protocol::{Error, Response, code, method};
use trama_tools::CancellationToken;

use crate::rpc::{self, Incoming};
use crate::session::{self, Session};

/// Os pedidos em andamento, pelo `id` em JSON, com o cancelamento de cada um.
type Running = Arc<Mutex<HashMap<String, CancellationToken>>>;

/// Atende a entrada padrão até ela fechar ou chegar o `shutdown`.
pub async fn serve() {
    let (lines, mut incoming) = mpsc::channel(16);
    // Uma thread solta, e não a leitura do tokio: o fim do cliente pelo `shutdown` não espera a
    // entrada fechar.
    let reader = std::thread::Builder::new()
        .name("trama-remote-stdin".to_owned())
        .spawn(move || read_lines(&lines));
    let (out, responses) = mpsc::unbounded_channel();
    let writer = tokio::spawn(write_lines(responses));
    let mut server = Server {
        session: None,
        running: Running::default(),
        tasks: JoinSet::new(),
        out,
    };
    while reader.is_ok()
        && let Some(line) = incoming.recv().await
    {
        if server.handle(&line).await == Flow::Stop {
            break;
        }
    }
    server.tasks.shutdown().await;
    drop(server);
    let _ = writer.await;
}

/// Manda cada linha da entrada, até ela fechar.
fn read_lines(lines: &mpsc::Sender<String>) {
    let mut stdin = BufReader::new(std::io::stdin().lock());
    let mut line = Vec::new();
    loop {
        line.clear();
        match stdin.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line).trim().to_owned();
                if !text.is_empty() && lines.blocking_send(text).is_err() {
                    return;
                }
            }
        }
    }
}

/// Escreve cada resposta numa linha da saída, até não haver mais quem responda.
async fn write_lines(mut responses: mpsc::UnboundedReceiver<Response>) {
    let mut stdout = tokio::io::stdout();
    while let Some(response) = responses.recv().await {
        let Ok(mut line) = serde_json::to_vec(&response) else {
            continue;
        };
        line.push(b'\n');
        if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() {
            return;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
}

struct Server {
    session: Option<Arc<Session>>,
    running: Running,
    tasks: JoinSet<()>,
    out: mpsc::UnboundedSender<Response>,
}

impl Server {
    async fn handle(&mut self, line: &str) -> Flow {
        while self.tasks.try_join_next().is_some() {}
        match rpc::parse(line) {
            Err(response) => self.send(*response),
            Ok(Incoming::Notification { method, params }) => {
                // Uma notificação não tem resposta, nem a de um erro.
                if method == method::CANCEL {
                    let _ = self.cancel(params);
                }
            }
            Ok(Incoming::Request { id, method, params }) => {
                return self.request(id, &method, params).await;
            }
        }
        Flow::Continue
    }

    async fn request(&mut self, id: Value, method: &str, params: Value) -> Flow {
        match method {
            method::INITIALIZE => {
                let result = self.initialize(params).await;
                self.reply(id, result);
            }
            method::SHUTDOWN => {
                self.reply(id, Ok(Value::Null));
                return Flow::Stop;
            }
            method::CANCEL => {
                let result = self.cancel(params).map(|()| Value::Null);
                self.reply(id, result);
            }
            _ if !session::METHODS.contains(&method) => self.reply(
                id,
                Err(Error::new(
                    code::METHOD_NOT_FOUND,
                    format!("o método `{method}` não existe"),
                )),
            ),
            _ => match self.session.clone() {
                None => self.reply(
                    id,
                    Err(Error::new(
                        code::NOT_INITIALIZED,
                        format!("`{method}` antes do `initialize`: a sessão começa por ele"),
                    )),
                ),
                Some(session) => self.spawn(session, id, method.to_owned(), params),
            },
        }
        Flow::Continue
    }

    async fn initialize(&mut self, params: Value) -> Result<Value, Error> {
        if self.session.is_some() {
            return Err(Error::new(
                code::ALREADY_INITIALIZED,
                "a sessão já recebeu o `initialize`",
            ));
        }
        let (session, result) = Session::start(params).await?;
        let result =
            serde_json::to_value(result).map_err(|error| rpc::internal(error.to_string()))?;
        let result = session.redacted(result);
        crate::panics::redact_with(session.redactions());
        self.session = Some(Arc::new(session));
        Ok(result)
    }

    /// Atende o pedido numa tarefa própria, que o cancelamento com o `id` dele alcança.
    fn spawn(&mut self, session: Arc<Session>, id: Value, method: String, params: Value) {
        let key = id.to_string();
        let cancel = CancellationToken::new();
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), cancel.clone());
        let running = Arc::clone(&self.running);
        let out = self.out.clone();
        self.tasks.spawn(async move {
            let result = session.call(&method, params, cancel).await;
            running
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            let _ = out.send(response(id, result));
        });
    }

    /// Cancela o pedido em andamento com o `id` dos parâmetros; um que já terminou não tem o que
    /// cancelar.
    fn cancel(&self, params: Value) -> Result<(), Error> {
        let id = session::cancelled(params)?;
        let token = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id.to_string())
            .cloned();
        if let Some(token) = token {
            token.cancel();
        }
        Ok(())
    }

    fn reply(&self, id: Value, result: Result<Value, Error>) {
        self.send(response(id, result));
    }

    fn send(&self, response: Response) {
        let _ = self.out.send(response);
    }
}

fn response(id: Value, result: Result<Value, Error>) -> Response {
    match result {
        Ok(result) => Response::result(id, result),
        Err(error) => Response::error(id, error),
    }
}
