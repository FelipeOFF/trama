//! O ambiente comum dos testes do `trama-llm`: o servidor local de teste, mensagens do transcript
//! e a leitura do stream até o fim.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

pub mod anthropic;
pub mod server;

use std::time::Duration;

use serde_json::Value;
use trama_core::{ContentBlock, Message, MessageId, Role, ThreadId, Timestamp, TurnId};
use trama_llm::{EventStream, Failure, Outcome, StreamEnd, StreamEvent};

pub use server::{Ending, Piece, Recorded, Reply, TestServer};

/// Quanto um teste espera pelo stream antes de desistir, para um defeito não travar a suíte.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// Uma mensagem do transcript com um bloco de texto.
pub fn message(role: Role, text: &str) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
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

/// O fim com falha de um stream, ou pânico se ele terminou de outro jeito.
pub fn failed(events: &[StreamEvent]) -> (&Failure, &StreamEnd) {
    match events.last() {
        Some(StreamEvent::End(end)) => match &end.outcome {
            Outcome::Failed(failure) => (failure, end),
            outcome => panic!("o stream terminou sem falha: {outcome:?}"),
        },
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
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
            match tokio::time::timeout(Duration::from_millis(200), connect).await {
                Ok(stream) => queued.push(stream.unwrap()),
                Err(_) => {
                    return Unopened {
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
