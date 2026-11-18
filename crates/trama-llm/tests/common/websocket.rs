//! O lado WebSocket do servidor local de teste (F16).
//!
//! Um request com `upgrade: websocket` vira uma conexão WebSocket, a menos que o teste tenha
//! roteirizado uma recusa. Na conexão, cada mensagem de texto que chega leva a próxima
//! [`WsReply`] da fila, a mesma para todas as conexões. O que o cliente manda fica registrado
//! com o número da conexão, na ordem das conexões aceitas.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::server::{Recorded, Reply, State, write_reply};

/// Um passo da resposta a uma mensagem.
#[derive(Debug, Clone)]
pub enum WsFrame {
    /// Um frame de texto.
    Text(String),
    /// Um frame binário.
    Binary(Vec<u8>),
    /// Uma pausa antes do próximo passo.
    Pause(Duration),
    /// Espera o heartbeat do cliente e responde.
    AwaitPing,
}

/// O que a conexão faz depois da resposta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsEnding {
    /// Continua aberta, esperando a próxima mensagem.
    Wait,
    /// Fecha a conexão.
    Close,
    /// Espera o heartbeat do cliente e não responde nada, nem a ele: a conexão fica parada.
    IgnorePing,
}

/// A resposta roteirizada a uma mensagem do cliente.
#[derive(Debug, Clone)]
pub struct WsReply {
    pub frames: Vec<WsFrame>,
    pub ending: WsEnding,
}

impl WsReply {
    /// Um frame de texto por evento de um roteiro SSE (o `data:` de cada um), e a conexão segue
    /// aberta.
    pub fn events(sse: &str) -> Self {
        let frames = sse
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|data| WsFrame::Text(data.to_owned()))
            .collect();
        Self {
            frames,
            ending: WsEnding::Wait,
        }
    }

    /// Acrescenta um passo.
    pub fn then(mut self, frame: WsFrame) -> Self {
        self.frames.push(frame);
        self
    }

    /// Troca o que a conexão faz depois da resposta.
    pub const fn ending(mut self, ending: WsEnding) -> Self {
        self.ending = ending;
        self
    }
}

/// O que o cliente mandou numa conexão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// Uma mensagem de texto, lida como JSON.
    Message(serde_json::Value),
    /// Um heartbeat.
    Ping,
    /// O cliente fechou a conexão.
    Closed,
}

#[derive(Debug, Default)]
pub(super) struct WsState {
    replies: VecDeque<WsReply>,
    refusals: VecDeque<Reply>,
    connections: usize,
    heard: Vec<(usize, Heard)>,
}

impl WsState {
    pub(super) fn reply(&mut self, reply: WsReply) {
        self.replies.push_back(reply);
    }

    pub(super) fn refuse(&mut self, reply: Reply) {
        self.refusals.push_back(reply);
    }

    pub(super) fn heard(&self) -> Vec<(usize, Heard)> {
        self.heard.clone()
    }
}

/// Se o request pede para virar WebSocket.
pub(super) fn is_upgrade(request: &Recorded) -> bool {
    request
        .header("upgrade")
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
}

/// Atende um pedido de WebSocket: recusa com a resposta roteirizada, ou aceita e responde às
/// mensagens.
pub(super) async fn serve(mut socket: TcpStream, request: &Recorded, state: Arc<Mutex<State>>) {
    let refusal = state.lock().unwrap().websocket.refusals.pop_front();
    if let Some(reply) = refusal {
        write_reply(socket, reply).await;
        return;
    }
    let key = request.header("sec-websocket-key").unwrap_or_default();
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\n\
         sec-websocket-accept: {}\r\n\r\n",
        derive_accept_key(key.as_bytes())
    );
    if socket.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let connection = {
        let mut state = state.lock().unwrap();
        state.websocket.connections += 1;
        state.websocket.connections - 1
    };
    let mut ws = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
    let hear = |heard: Heard| {
        state
            .lock()
            .unwrap()
            .websocket
            .heard
            .push((connection, heard));
    };
    loop {
        let message = match ws.next().await {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Ping(_))) => {
                hear(Heard::Ping);
                continue;
            }
            Some(Ok(Message::Close(_)) | Err(_)) | None => {
                hear(Heard::Closed);
                return;
            }
            Some(Ok(_)) => continue,
        };
        hear(Heard::Message(
            serde_json::from_str(message.as_str()).expect("a mensagem não é JSON"),
        ));
        let reply = state.lock().unwrap().websocket.replies.pop_front();
        // Sem resposta roteirizada, a conexão fecha.
        let Some(reply) = reply else {
            let _ = ws.close(None).await;
            return;
        };
        if !play(&mut ws, reply, &hear).await {
            return;
        }
    }
}

/// Toca a resposta; `false` quando a conexão não segue.
async fn play(
    ws: &mut WebSocketStream<TcpStream>,
    reply: WsReply,
    hear: &(impl Fn(Heard) + Sync),
) -> bool {
    for frame in reply.frames {
        match frame {
            WsFrame::Text(text) => {
                if ws.send(Message::text(text)).await.is_err() {
                    return false;
                }
            }
            WsFrame::Binary(bytes) => {
                if ws.send(Message::binary(bytes)).await.is_err() {
                    return false;
                }
            }
            WsFrame::Pause(pause) => tokio::time::sleep(pause).await,
            WsFrame::AwaitPing => {
                if !await_ping(ws, hear).await {
                    return false;
                }
                // O pong que a leitura do ping deixou na fila sai agora.
                if ws.flush().await.is_err() {
                    return false;
                }
            }
        }
    }
    match reply.ending {
        WsEnding::Wait => true,
        WsEnding::Close => {
            let _ = ws.close(None).await;
            false
        }
        WsEnding::IgnorePing => {
            if await_ping(ws, hear).await {
                // Sem ler nem escrever mais, o pong nunca sai.
                std::future::pending::<()>().await;
            }
            false
        }
    }
}

/// Lê até o heartbeat do cliente; `false` quando a conexão acaba antes.
async fn await_ping(ws: &mut WebSocketStream<TcpStream>, hear: &(impl Fn(Heard) + Sync)) -> bool {
    loop {
        match ws.next().await {
            Some(Ok(Message::Ping(_))) => {
                hear(Heard::Ping);
                return true;
            }
            Some(Ok(Message::Close(_)) | Err(_)) | None => {
                hear(Heard::Closed);
                return false;
            }
            Some(Ok(_)) => {}
        }
    }
}
