//! O ambiente comum dos testes do `trama-llm`: o servidor local de teste, mensagens do transcript
//! e a leitura do stream até o fim.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

pub mod anthropic;
pub mod chat;
pub mod copilot;
pub mod external;
pub mod gemini;
pub mod keys;
pub mod login;
pub mod openai;
pub mod opencode;
pub mod server;
pub mod websocket;

use std::time::Duration;

use serde_json::Value;
use trama_core::{ContentBlock, Message, MessageId, Role, ThreadId, Timestamp, TurnId};
use trama_llm::{EventStream, StreamEvent};

pub use keys::MemoryKey;
pub use server::{Ending, Piece, Recorded, Reply, TestServer};
pub use websocket::{Heard, WsEnding, WsFrame, WsReply};

/// Quanto um teste espera pelo stream antes de desistir, para um defeito não travar a suíte.
/// Folgado para a máquina carregada: o prazo só declara a falha.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// Uma mensagem do transcript com um bloco de texto.
pub fn message(role: Role, text: &str) -> Message {
    blocks(
        role,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

/// Uma mensagem do transcript com estes blocos.
pub fn blocks(role: Role, content: Vec<ContentBlock>) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content,
        created_at: Timestamp::from_millis(0),
    }
}

/// Uma linha de evento SSE: `event:` com o nome e `data:` com o JSON, terminada em linha vazia.
pub fn sse(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// Lê o stream até ele acabar e devolve todos os eventos, o fim inclusive.
pub async fn collect(stream: EventStream) -> Vec<StreamEvent> {
    collect_within(stream, PATIENCE).await
}

/// Como [`collect`], com outra paciência.
pub async fn collect_within(mut stream: EventStream, patience: Duration) -> Vec<StreamEvent> {
    tokio::time::timeout(patience, async move {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("o stream não terminou a tempo")
}

/// O próximo evento do stream, sem esperar além da paciência.
pub async fn next(stream: &mut EventStream) -> Option<StreamEvent> {
    tokio::time::timeout(PATIENCE, stream.next())
        .await
        .expect("o stream não mandou evento a tempo")
}

/// Um endereço local que aceita o pedido de conexão mas nunca a abre: a fila do listener está
/// cheia, então o sistema ignora os pedidos novos. Fica assim enquanto o valor vive.
#[derive(Debug)]
pub struct Unopened {
    pub addr: std::net::SocketAddr,
    _listener: tokio::net::TcpListener,
    _queued: Vec<tokio::net::TcpStream>,
}

impl Unopened {
    pub async fn start() -> Self {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = socket.listen(1).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut queued = Vec::new();
        // Enche a fila; o tamanho dela depende do sistema.
        for _ in 0..64 {
            let connect = tokio::net::TcpStream::connect(addr);
            // Uma conexão que não abre em 1 s ficou na fila cheia; abaixo disso, pode ser só a carga.
            match tokio::time::timeout(Duration::from_secs(1), connect).await {
                Ok(stream) => queued.push(stream.unwrap()),
                Err(_) => {
                    return Self {
                        addr,
                        _listener: listener,
                        _queued: queued,
                    };
                }
            }
        }
        panic!("a fila do listener não encheu");
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }
}
