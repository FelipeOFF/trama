//! Servidor HTTP local de teste para o registry e as releases: HTTP/1.1 escrito à mão sobre
//! tokio, como o da M3a, com respostas por caminho.
//!
//! Cada caminho tem uma fila de respostas; cada request leva a primeira, e com a fila vazia a
//! última servida se repete. Caminho sem resposta recebe 404. A conexão fecha depois de cada resposta.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// Um request que chegou ao servidor.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Os headers na ordem em que chegaram, com o nome em minúsculas.
    pub headers: Vec<(String, String)>,
}

impl Recorded {
    /// O valor do header `name`, se veio.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Uma resposta roteirizada.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    /// Um 200 com o corpo JSON.
    pub fn json(body: &serde_json::Value) -> Self {
        Self::bytes(body.to_string().into_bytes()).header("content-type", "application/json")
    }

    /// Um 200 com estes bytes.
    pub const fn bytes(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body,
        }
    }

    /// Uma resposta sem corpo com este status.
    pub const fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

#[derive(Debug, Default)]
struct State {
    routes: HashMap<String, VecDeque<Reply>>,
    served: HashMap<String, Reply>,
    requests: Vec<Recorded>,
}

/// O servidor, ouvindo numa porta livre de `127.0.0.1` até ser descartado.
#[derive(Debug)]
pub struct TestServer {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    accept: JoinHandle<()>,
}

impl TestServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let accept = tokio::spawn(accept(listener, Arc::clone(&state)));
        Self {
            addr,
            state,
            accept,
        }
    }

    /// O endereço de `path`, como `http://127.0.0.1:1234/registry.json`.
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    /// Põe uma resposta no fim da fila de `path`.
    pub fn route(&self, path: &str, reply: Reply) {
        self.state
            .lock()
            .unwrap()
            .routes
            .entry(path.to_owned())
            .or_default()
            .push_back(reply);
    }

    /// Os requests recebidos até aqui, na ordem de chegada.
    pub fn requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().requests.clone()
    }

    /// Os caminhos pedidos até aqui, na ordem de chegada.
    pub fn paths(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .map(|request| request.path)
            .collect()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn accept(listener: TcpListener, state: Arc<Mutex<State>>) {
    while let Ok((socket, _)) = listener.accept().await {
        tokio::spawn(serve(socket, Arc::clone(&state)));
    }
}

async fn serve(mut socket: TcpStream, state: Arc<Mutex<State>>) {
    let Some(request) = read_request(&mut socket).await else {
        return;
    };
    let reply = {
        let mut state = state.lock().unwrap();
        let next = state
            .routes
            .get_mut(&request.path)
            .and_then(VecDeque::pop_front);
        let reply = match next {
            Some(reply) => {
                state.served.insert(request.path.clone(), reply.clone());
                Some(reply)
            }
            None => state.served.get(&request.path).cloned(),
        };
        state.requests.push(request);
        reply
    };
    let reply = reply.unwrap_or_else(|| Reply::status(404));
    let mut head = format!(
        "HTTP/1.1 {} Scripted\r\ncontent-length: {}\r\nconnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        use std::fmt::Write as _;
        write!(head, "{name}: {value}\r\n").unwrap();
    }
    head.push_str("\r\n");
    let _ = socket.write_all(head.as_bytes()).await;
    let _ = socket.write_all(&reply.body).await;
    let _ = socket.shutdown().await;
}

async fn read_request(socket: &mut TcpStream) -> Option<Recorded> {
    let mut buffer = Vec::new();
    loop {
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        let mut chunk = [0; 4096];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let head = String::from_utf8_lossy(&buffer).into_owned();
    let mut lines = head.split("\r\n");
    let mut start = lines.next()?.split(' ');
    let method = start.next()?.to_owned();
    let path = start.next()?.to_owned();
    let headers = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    Some(Recorded {
        method,
        path,
        headers,
    })
}
