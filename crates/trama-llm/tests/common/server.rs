//! Servidor local de teste (F16): HTTP/1.1 escrito à mão sobre tokio.
//!
//! Cada conexão recebe um request, que fica registrado com headers e corpo, e responde com a
//! próxima [`Reply`] da fila, na ordem em que foram roteirizadas. O corpo sai em
//! `transfer-encoding: chunked`, um chunk por pedaço, então o cliente recebe cada pedaço sozinho.
//! A conexão fecha depois de cada resposta.
//!
//! Um request com `upgrade: websocket` vira uma conexão WebSocket ([`super::websocket`]).
//!
//! Para estender (rotas por caminho), o ponto de entrada é [`serve`]: ele lê o request e decide o
//! que responder.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::websocket::{self, Heard, WsReply, WsState};

/// Um request que chegou ao servidor.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    /// O caminho, com a query.
    pub path: String,
    /// Os headers na ordem em que chegaram, com o nome em minúsculas.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Quando o request terminou de chegar.
    pub received_at: Instant,
}

impl Recorded {
    /// O valor do header `name`, se veio.
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }

    /// O corpo lido como JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("o corpo do request não é JSON")
    }

    /// O corpo lido como formulário (`application/x-www-form-urlencoded`).
    pub fn form(&self) -> BTreeMap<String, String> {
        url::form_urlencoded::parse(&self.body)
            .into_owned()
            .collect()
    }
}

/// Um pedaço do corpo da resposta.
#[derive(Debug, Clone)]
pub enum Piece {
    /// Bytes que vão num chunk só.
    Bytes(Vec<u8>),
    /// Uma pausa antes do próximo pedaço.
    Pause(Duration),
    /// Espera o teste liberar o próximo pedaço.
    Wait(Arc<Notify>),
}

/// Como a resposta termina depois do último pedaço.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Fecha o corpo direito e a conexão.
    Finish,
    /// Fecha a conexão sem fechar o corpo, como uma queda de rede no meio do stream.
    Cut,
    /// Deixa a conexão aberta e parada até o cliente desistir.
    Hang,
}

/// Uma resposta roteirizada.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<Piece>,
    pub ending: Ending,
}

impl Reply {
    /// Um 200 com `text/event-stream` e o corpo num pedaço só.
    pub fn sse(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: vec![Piece::Bytes(body.into().into_bytes())],
            ending: Ending::Finish,
        }
    }

    /// Uma resposta com `status` e um corpo JSON.
    pub fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: vec![Piece::Bytes(body.to_string().into_bytes())],
            ending: Ending::Finish,
        }
    }

    /// Uma resposta com `status` e um corpo de texto puro.
    pub fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
            body: vec![Piece::Bytes(body.as_bytes().to_vec())],
            ending: Ending::Finish,
        }
    }

    /// Acrescenta um header.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Reparte o corpo em pedaços de no máximo `size` bytes, sem respeitar linhas nem caracteres.
    pub fn in_pieces(mut self, size: usize) -> Self {
        let bytes = self.body_bytes();
        self.body = bytes
            .chunks(size)
            .map(|piece| Piece::Bytes(piece.to_vec()))
            .collect();
        self
    }

    /// Acrescenta um pedaço ao corpo.
    pub fn then(mut self, piece: Piece) -> Self {
        self.body.push(piece);
        self
    }

    /// Troca o fim da resposta.
    pub const fn ending(mut self, ending: Ending) -> Self {
        self.ending = ending;
        self
    }

    fn body_bytes(&self) -> Vec<u8> {
        self.body
            .iter()
            .filter_map(|piece| match piece {
                Piece::Bytes(bytes) => Some(bytes.as_slice()),
                Piece::Pause(_) | Piece::Wait(_) => None,
            })
            .flatten()
            .copied()
            .collect()
    }
}

#[derive(Debug, Default)]
pub(super) struct State {
    replies: VecDeque<Reply>,
    requests: Vec<Recorded>,
    /// As respostas fixas, por método e caminho sem a query.
    fixed: Vec<(String, String, Reply)>,
    /// Os requests atendidos por uma resposta fixa.
    fixed_requests: Vec<Recorded>,
    /// A fila à parte dos requests que um predicado escolhe.
    side: Side,
    /// The queue of the turn summaries the runtime asks for after each turn (#171).
    summaries: Side,
    pub(super) websocket: WsState,
}

/// Quais requests vão para a fila à parte.
type SideMatch = Box<dyn Fn(&Recorded) -> bool + Send>;

/// Uma fila de respostas à parte, para os requests que `matches` aceita.
#[derive(Default)]
struct Side {
    matches: Option<SideMatch>,
    replies: VecDeque<Reply>,
    fallback: Option<Reply>,
    requests: Vec<Recorded>,
}

impl std::fmt::Debug for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Side")
            .field("replies", &self.replies)
            .field("requests", &self.requests)
            .finish_non_exhaustive()
    }
}

impl Side {
    /// The side's reply, when the request is the side's; the request is kept in it.
    fn take(&mut self, request: &Recorded) -> Option<Reply> {
        if !self
            .matches
            .as_ref()
            .is_some_and(|matches| matches(request))
        {
            return None;
        }
        self.requests.push(request.clone());
        self.replies.pop_front().or_else(|| self.fallback.clone())
    }
}

impl State {
    /// A resposta da fila à parte, se o request é dela; ele fica registrado nela.
    fn side_reply(&mut self, request: &Recorded) -> Option<Reply> {
        if let Some(reply) = self.summaries.take(request) {
            return Some(reply);
        }
        self.side.take(request)
    }

    fn fixed_reply(&self, request: &Recorded) -> Option<Reply> {
        let path = request.path.split('?').next().unwrap_or_default();
        self.fixed
            .iter()
            .find(|(method, fixed, _)| *method == request.method && fixed == path)
            .map(|(_, _, reply)| reply.clone())
    }
}

/// Se o request é o pedido de título da thread que o runtime faz ao lado do turno (H19), pela marca
/// que envolve a conversa nele. The "Auto-tag Thread" request (L57) marks it `<transcript`, as
/// the reference's.
pub fn is_title_request(request: &Recorded) -> bool {
    let body = String::from_utf8_lossy(&request.body);
    body.contains("<thread_transcript") || body.contains("<transcript ")
}

/// Whether the request is the summary of a finished turn (#171), by the tag around the person's
/// request in it.
pub fn is_turn_summary_request(request: &Recorded) -> bool {
    String::from_utf8_lossy(&request.body).contains("<user_request")
}

/// O servidor, ouvindo numa porta livre de `127.0.0.1` até ser descartado.
#[derive(Debug)]
pub struct TestServer {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    accept: JoinHandle<()>,
}

impl TestServer {
    /// Sobe o servidor sem nenhuma resposta roteirizada, com os pedidos de título da thread do
    /// runtime (H19) desviados para a fila à parte: cada um que o teste não roteiriza leva um 400,
    /// que o provider não repete.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        state.lock().unwrap().side = Side {
            matches: Some(Box::new(is_title_request)),
            fallback: Some(Reply::json(
                400,
                serde_json::json!({ "error": "o teste não roteirizou o pedido de título" }),
            )),
            ..Side::default()
        };
        state.lock().unwrap().summaries = Side {
            matches: Some(Box::new(is_turn_summary_request)),
            fallback: Some(Reply::json(
                400,
                serde_json::json!({ "error": "the test did not script the turn summary" }),
            )),
            ..Side::default()
        };
        let accept = tokio::spawn(accept(listener, Arc::clone(&state)));
        Self {
            addr,
            state,
            accept,
        }
    }

    /// O endereço base, como `http://127.0.0.1:1234`.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Põe uma resposta no fim da fila; cada request leva a primeira da fila.
    pub fn reply(&self, reply: Reply) {
        self.state.lock().unwrap().replies.push_back(reply);
    }

    /// Os requests recebidos até aqui, na ordem de chegada, sem os que tiveram resposta fixa. Os
    /// pedidos de WebSocket entram também, como `GET` com `upgrade: websocket`.
    pub fn requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().requests.clone()
    }

    /// Responde todo request `method` em `path` (sem a query) com `reply`, sem tirar nada da fila,
    /// como uma listagem de modelos que vale para o teste inteiro. Esses requests ficam fora de
    /// [`TestServer::requests`] e entram em [`TestServer::fixed_requests`]. Uma resposta fixa
    /// nova para o mesmo método e caminho troca a anterior.
    pub fn always(&self, method: &str, path: &str, reply: Reply) {
        let mut state = self.state.lock().unwrap();
        state
            .fixed
            .retain(|(fixed_method, fixed, _)| !(fixed_method == method && fixed == path));
        state
            .fixed
            .push((method.to_owned(), path.to_owned(), reply));
    }

    /// Os requests atendidos por uma resposta fixa, na ordem de chegada.
    pub fn fixed_requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().fixed_requests.clone()
    }

    /// Desvia para uma fila à parte os requests que `matches` aceita, como os pedidos auxiliares
    /// que correm ao lado de um turno: cada um leva a próxima resposta de
    /// [`TestServer::side_reply`] ou, com essa fila vazia, `fallback`. Eles ficam fora de
    /// [`TestServer::requests`] e entram em [`TestServer::side_requests`]. Chamar de novo troca o
    /// predicado e a resposta de reserva, e as respostas já postas na fila ficam.
    pub fn side(&self, matches: impl Fn(&Recorded) -> bool + Send + 'static, fallback: Reply) {
        let mut state = self.state.lock().unwrap();
        state.side.matches = Some(Box::new(matches));
        state.side.fallback = Some(fallback);
    }

    /// Põe uma resposta no fim da fila à parte.
    pub fn side_reply(&self, reply: Reply) {
        self.state.lock().unwrap().side.replies.push_back(reply);
    }

    /// Os requests da fila à parte, na ordem de chegada.
    pub fn side_requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().side.requests.clone()
    }

    /// Puts a reply at the end of the queue of the turn summaries; without one, a summary request
    /// gets a 400.
    pub fn summary_reply(&self, reply: Reply) {
        self.state
            .lock()
            .unwrap()
            .summaries
            .replies
            .push_back(reply);
    }

    /// The turn summary requests, in the order they came.
    pub fn summary_requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().summaries.requests.clone()
    }

    /// O endereço WebSocket de `path`, como `ws://127.0.0.1:1234/responses`.
    pub fn ws_url(&self, path: &str) -> String {
        format!("ws://{}{path}", self.addr)
    }

    /// Põe uma resposta WebSocket no fim da fila; cada mensagem de texto, em qualquer conexão,
    /// leva a primeira da fila.
    pub fn websocket(&self, reply: WsReply) {
        self.state.lock().unwrap().websocket.reply(reply);
    }

    /// Recusa o próximo pedido de WebSocket com esta resposta HTTP.
    pub fn refuse_websocket(&self, reply: Reply) {
        self.state.lock().unwrap().websocket.refuse(reply);
    }

    /// O que os clientes mandaram pelo WebSocket, com o número da conexão (0 na primeira).
    pub fn heard(&self) -> Vec<(usize, Heard)> {
        self.state.lock().unwrap().websocket.heard()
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

/// Atende uma conexão: registra o request e responde com a próxima resposta da fila.
async fn serve(mut socket: TcpStream, state: Arc<Mutex<State>>) {
    let Some(request) = read_request(&mut socket).await else {
        return;
    };
    if websocket::is_upgrade(&request) {
        state.lock().unwrap().requests.push(request.clone());
        websocket::serve(socket, &request, state).await;
        return;
    }
    let reply = {
        let mut state = state.lock().unwrap();
        if let Some(reply) = state.side_reply(&request) {
            Some(reply)
        } else if let Some(reply) = state.fixed_reply(&request) {
            state.fixed_requests.push(request);
            Some(reply)
        } else {
            state.requests.push(request);
            state.replies.pop_front()
        }
    };
    let reply = reply.unwrap_or_else(|| {
        Reply::json(
            599,
            serde_json::json!({ "error": "o teste não roteirizou resposta para este request" }),
        )
    });
    write_reply(socket, reply).await;
}

async fn read_request(socket: &mut TcpStream) -> Option<Recorded> {
    let mut buffer = Vec::new();
    let head_end = loop {
        if let Some(end) = find(&buffer, b"\r\n\r\n") {
            break end;
        }
        let mut chunk = [0; 4096];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut start = lines.next()?.split(' ');
    let method = start.next()?.to_owned();
    let path = start.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = [0; 4096];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Some(Recorded {
        method,
        path,
        headers,
        body,
        received_at: Instant::now(),
    })
}

pub(super) async fn write_reply(mut socket: TcpStream, reply: Reply) {
    let mut head = format!("HTTP/1.1 {} Scripted\r\n", reply.status);
    for (name, value) in &reply.headers {
        use std::fmt::Write as _;
        write!(head, "{name}: {value}\r\n").unwrap();
    }
    head.push_str("transfer-encoding: chunked\r\nconnection: close\r\n\r\n");
    if socket.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    for piece in reply.body {
        match piece {
            Piece::Bytes(bytes) if bytes.is_empty() => {}
            Piece::Bytes(bytes) => {
                let mut chunk = format!("{:x}\r\n", bytes.len()).into_bytes();
                chunk.extend_from_slice(&bytes);
                chunk.extend_from_slice(b"\r\n");
                if socket.write_all(&chunk).await.is_err() || socket.flush().await.is_err() {
                    return;
                }
            }
            Piece::Pause(pause) => tokio::time::sleep(pause).await,
            Piece::Wait(release) => release.notified().await,
        }
    }
    match reply.ending {
        Ending::Finish => {
            let _ = socket.write_all(b"0\r\n\r\n").await;
            let _ = socket.shutdown().await;
        }
        Ending::Cut => drop(socket),
        Ending::Hang => {
            // Segura o socket aberto até o cliente fechar a conexão.
            let mut sink = [0; 64];
            while matches!(socket.read(&mut sink).await, Ok(read) if read > 0) {}
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
