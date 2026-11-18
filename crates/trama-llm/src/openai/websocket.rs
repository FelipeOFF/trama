//! A Responses API por WebSocket (F23).
//!
//! O request vai num frame `response.create` com o mesmo corpo do HTTP, sem `stream`, e cada frame
//! de texto que volta é um evento, lido pelo mesmo mapper do SSE. O endereço e os headers do
//! pedido de conexão vêm de quem usa o transporte, para servir a outros backends da Responses.
//!
//! A conexão de uma resposta que terminou fica guardada para o próximo request da mesma thread,
//! por até 900 s sem uso.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{self, HeaderMap, HeaderValue};
use serde_json::Value;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use trama_core::{FailureCategory, ThreadId};

use super::events::Responses;
use super::failure;
use crate::Failure;
use crate::stream::{self, Attempt, Step};

/// Uma conexão WebSocket aberta.
type Socket = WebSocketStream<reqwest::Upgraded>;

/// Quanto uma conexão guardada vale sem uso, como na referência.
const IDLE_TTL: Duration = Duration::from_secs(900);

/// Quanto a leitura espera sem tráfego antes de mandar um heartbeat.
const QUIET_BEFORE_HEARTBEAT: Duration = Duration::from_secs(180);

/// Quanto o heartbeat espera por qualquer resposta antes de dar a conexão por perdida.
const HEARTBEAT_DEADLINE: Duration = Duration::from_secs(15);

/// O transporte WebSocket de um backend da Responses. Os clones dividem as conexões guardadas.
#[derive(Clone)]
pub(crate) struct WebSocket {
    /// O endereço `ws://` ou `wss://`.
    url: String,
    /// Só HTTP/1.1: o pedido de conexão é um upgrade.
    client: reqwest::Client,
    connections: ThreadConnections,
}

impl fmt::Debug for WebSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocket")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl WebSocket {
    /// O transporte em `url`, desistindo da conexão que não abre em `connect_timeout`.
    pub(crate) fn new(url: impl Into<String>, connect_timeout: Duration) -> Self {
        WebSocket {
            url: url.into(),
            client: client(connect_timeout),
            connections: ThreadConnections::default(),
        }
    }

    /// Troca quanto o transporte espera a conexão abrir.
    pub(crate) fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.client = client(connect_timeout);
        self
    }

    /// Manda o request (`message`, de [`response_create`]) da `thread` e lê até o primeiro
    /// evento, na conexão guardada da thread ou numa nova.
    ///
    /// A conexão guardada que falha antes do primeiro evento, porque fechou ou recusou o request,
    /// dá lugar a uma conexão nova com o mesmo request, como na referência. `headers` vão no
    /// pedido de conexão, além da chave como bearer. A falha aqui é o que o provider decide se cai
    /// para o SSE.
    pub(crate) async fn open(
        &self,
        thread: ThreadId,
        api_key: &str,
        headers: HeaderMap,
        message: &str,
    ) -> Result<WsAttempt, Failure> {
        if let Some(socket) = self.connections.take(thread)
            && let Ok(attempt) = self.send(socket, thread, message).await
        {
            return Ok(attempt);
        }
        let socket = self.connect(api_key, headers).await?;
        self.send(socket, thread, message).await
    }

    /// Manda o request na conexão e lê até o primeiro evento, que decide: uma falha nele ainda
    /// pode ir para outra conexão ou para o SSE.
    async fn send(
        &self,
        mut socket: Socket,
        thread: ThreadId,
        message: &str,
    ) -> Result<WsAttempt, Failure> {
        socket
            .send(Message::text(message))
            .await
            .map_err(|error| network(&error))?;
        let mut attempt = WsAttempt {
            socket: Some(socket),
            mapper: Responses::default(),
            steps: VecDeque::new(),
            connections: self.connections.clone(),
            thread,
        };
        while attempt.steps.is_empty() {
            let text = attempt.receive().await?;
            attempt.mapper.event(&text, &mut attempt.steps);
        }
        if let Some(Step::Failed(_)) = attempt.steps.front()
            && let Some(Step::Failed(failure)) = attempt.steps.pop_front()
        {
            return Err(failure);
        }
        Ok(attempt)
    }

    /// Abre a conexão: um `GET` com upgrade para WebSocket.
    async fn connect(&self, api_key: &str, headers: HeaderMap) -> Result<Socket, Failure> {
        let key = generate_key();
        let response = self
            .client
            .get(http_url(&self.url))
            .headers(headers)
            .bearer_auth(api_key.trim())
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &key)
            .send()
            .await
            .map_err(|error| stream::network(&error))?;
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return Err(failure::error_response(response).await);
        }
        let accept = HeaderValue::from_str(&derive_accept_key(key.as_bytes())).ok();
        if response.headers().get(header::SEC_WEBSOCKET_ACCEPT) != accept.as_ref() {
            return Err(Failure::new(
                FailureCategory::Network,
                None,
                "o servidor aceitou o WebSocket com uma chave errada",
            ));
        }
        let upgraded = response
            .upgrade()
            .await
            .map_err(|error| stream::network(&error))?;
        Ok(WebSocketStream::from_raw_socket(upgraded, Role::Client, None).await)
    }
}

/// O frame do request: o corpo do HTTP sem `stream`, com o tipo da mensagem.
pub(crate) fn response_create(body: &Value) -> String {
    let mut message = body.clone();
    if let Value::Object(fields) = &mut message {
        fields.remove("stream");
        fields.insert("type".to_owned(), Value::from("response.create"));
    }
    message.to_string()
}

/// As conexões paradas, por thread, à espera do próximo request.
#[derive(Clone, Default)]
struct ThreadConnections(Arc<Mutex<HashMap<ThreadId, Idle>>>);

/// Uma conexão parada, desde quando.
struct Idle {
    socket: Socket,
    since: Instant,
}

impl Idle {
    fn expired(&self) -> bool {
        self.since.elapsed() >= IDLE_TTL
    }
}

impl ThreadConnections {
    /// A conexão guardada da thread, que sai da guarda. A vencida fecha.
    fn take(&self, thread: ThreadId) -> Option<Socket> {
        let idle = self.lock().remove(&thread)?;
        (!idle.expired()).then_some(idle.socket)
    }

    /// Guarda a conexão da thread, que terminou uma resposta, e fecha as vencidas das threads que
    /// não voltaram.
    fn keep(&self, thread: ThreadId, socket: Socket) {
        let since = Instant::now();
        let mut connections = self.lock();
        connections.retain(|_, idle| !idle.expired());
        connections.insert(thread, Idle { socket, since });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, Idle>> {
        // Nada pode deixar o mapa pela metade: um pânico com a guarda aberta não estraga nada.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Uma resposta lida pelo WebSocket.
pub(crate) struct WsAttempt {
    /// A conexão, até a resposta terminar.
    socket: Option<Socket>,
    mapper: Responses,
    steps: VecDeque<Step>,
    connections: ThreadConnections,
    thread: ThreadId,
}

impl WsAttempt {
    /// O próximo frame de texto.
    async fn receive(&mut self) -> Result<String, Failure> {
        let Some(socket) = &mut self.socket else {
            return Err(Failure::new(
                FailureCategory::Internal,
                None,
                "a resposta pelo WebSocket já tinha terminado",
            ));
        };
        let mut deadline = Instant::now() + QUIET_BEFORE_HEARTBEAT;
        let mut pinged = false;
        loop {
            let frame = match tokio::time::timeout_at(deadline, socket.next()).await {
                Ok(frame) => frame,
                Err(_) if pinged => {
                    return Err(Failure::new(
                        FailureCategory::Network,
                        None,
                        "o WebSocket da OpenAI não respondeu ao heartbeat em 15 s, depois de 180 s \
                         sem tráfego",
                    ));
                }
                Err(_) => {
                    socket
                        .send(Message::Ping(Default::default()))
                        .await
                        .map_err(|error| network(&error))?;
                    pinged = true;
                    deadline = Instant::now() + HEARTBEAT_DEADLINE;
                    continue;
                }
            };
            // Qualquer frame, o pong inclusive, conta como tráfego.
            pinged = false;
            deadline = Instant::now() + QUIET_BEFORE_HEARTBEAT;
            match frame {
                Some(Ok(Message::Text(text))) => return Ok(text.as_str().to_owned()),
                Some(Ok(Message::Binary(_))) => {
                    return Err(Failure::new(
                        FailureCategory::Internal,
                        None,
                        "a OpenAI mandou um frame binário no WebSocket",
                    ));
                }
                Some(Ok(Message::Close(_))) | None => {
                    return Err(Failure::new(
                        FailureCategory::Network,
                        None,
                        "o WebSocket da OpenAI fechou antes do fim da resposta",
                    ));
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(network(&error)),
            }
        }
    }
}

impl Attempt for WsAttempt {
    async fn next(&mut self) -> Step {
        loop {
            if let Some(step) = self.steps.pop_front() {
                // Só a conexão de uma resposta inteira serve à próxima: numa falha, podem vir
                // ainda eventos desta.
                if let Step::Completed(_) = step
                    && let Some(socket) = self.socket.take()
                {
                    self.connections.keep(self.thread, socket);
                }
                return step;
            }
            match self.receive().await {
                Ok(text) => self.mapper.event(&text, &mut self.steps),
                Err(failure) => return Step::Failed(failure),
            }
        }
    }
}

/// O cliente do pedido de conexão: só HTTP/1.1, que é onde o upgrade existe.
fn client(connect_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .http1_only()
        .build()
        .expect("o cliente HTTP monta com a configuração fixa do Trama")
}

/// O endereço HTTP do pedido de conexão: `wss://` vira `https://` e `ws://` vira `http://`.
fn http_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        url.to_owned()
    }
}

/// A falha de um erro de rede no WebSocket.
fn network(error: &tokio_tungstenite::tungstenite::Error) -> Failure {
    Failure::new(
        FailureCategory::Network,
        None,
        format!("falha de rede no WebSocket: {error}"),
    )
}
