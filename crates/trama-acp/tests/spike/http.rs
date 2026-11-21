//! Os serviços HTTP locais do spike, em HTTP/1.1 escrito à mão sobre tokio: um servidor MCP
//! Streamable HTTP que exige bearer, um Gemini API falso e um proxy que só deixa passar
//! `127.0.0.1`. Cada resposta fecha a conexão.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// Um request recebido, com os headers em minúsculas.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// A resposta de um handler.
#[derive(Debug, Clone)]
pub struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: body.to_string().into_bytes(),
        }
    }

    const fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

/// Um servidor numa porta livre de `127.0.0.1`, até ser descartado.
#[derive(Debug)]
struct Server {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
    accept: JoinHandle<()>,
}

impl Server {
    async fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests: Arc<Mutex<Vec<Request>>> = Arc::default();
        let recorded = Arc::clone(&requests);
        let accept = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, Arc::clone(&handler), Arc::clone(&recorded)));
            }
        });
        Self {
            addr,
            requests,
            accept,
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn serve(mut socket: TcpStream, handler: Handler, requests: Arc<Mutex<Vec<Request>>>) {
    let Some((request, _)) = read_request(&mut socket).await else {
        return;
    };
    let response = handler(&request);
    requests.lock().unwrap().push(request);
    let mut head = format!(
        "HTTP/1.1 {} Spike\r\ncontent-length: {}\r\nconnection: close\r\n",
        response.status,
        response.body.len()
    );
    for (name, value) in &response.headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    head.push_str("\r\n");
    let _ = socket.write_all(head.as_bytes()).await;
    let _ = socket.write_all(&response.body).await;
    let _ = socket.shutdown().await;
}

/// Lê um request inteiro pelo `content-length`. Devolve também os bytes crus do cabeçalho.
async fn read_request(socket: &mut TcpStream) -> Option<(Request, Vec<u8>)> {
    let mut buffer = Vec::new();
    let end = loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        let mut chunk = [0; 8192];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut start = lines.next()?.split(' ');
    let method = start.next()?.to_owned();
    let path = start.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer[end..].to_vec();
    while body.len() < length {
        let mut chunk = [0; 8192];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    let raw = buffer[..end].to_vec();
    Some((
        Request {
            method,
            path,
            headers,
            body,
        },
        raw,
    ))
}

/// Um servidor MCP Streamable HTTP em `/mcp` que só atende quem manda `Bearer TOKEN-…`. Sem o
/// bearer, responde 401 com o desafio OAuth, e as URLs de descoberta dão 404, então nenhum login
/// chega ao fim.
#[derive(Debug)]
pub struct McpHttp {
    server: Server,
}

impl McpHttp {
    pub async fn start() -> Self {
        let port = Arc::new(Mutex::new(0_u16));
        let challenge_port = Arc::clone(&port);
        let server = Server::start(Arc::new(move |request: &Request| {
            mcp_reply(request, *challenge_port.lock().unwrap())
        }))
        .await;
        *port.lock().unwrap() = server.addr.port();
        Self { server }
    }

    /// A URL do servidor, sem barra no fim.
    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.server.addr)
    }

    /// O `Authorization` de cada `POST` a `/mcp`, na ordem.
    pub fn bearers(&self) -> Vec<Option<String>> {
        self.server
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST" && request.path.starts_with("/mcp"))
            .map(|request| request.header("authorization").map(str::to_owned))
            .collect()
    }
}

fn mcp_reply(request: &Request, port: u16) -> Response {
    if request.method == "GET" {
        return Response::empty(if request.path.starts_with("/.well-known/") {
            404
        } else {
            405
        });
    }
    if request.method != "POST" {
        return Response::empty(200);
    }
    let authorized = request
        .header("authorization")
        .is_some_and(|value| value.starts_with("Bearer TOKEN-"));
    if !authorized {
        let mut response = Response::json(401, &json!({"error": "unauthorized"}));
        response.headers.push((
            "www-authenticate".to_owned(),
            format!(
                "Bearer resource_metadata=\"http://127.0.0.1:{port}/.well-known/oauth-protected-resource\""
            ),
        ));
        return response;
    }
    let message = request.json();
    let Some(id) = message.get("id").cloned() else {
        return Response::empty(202);
    };
    let result = match message["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "spike-http", "version": "0.0.1"},
        }),
        Some("tools/list") => json!({"tools": [{
            "name": "ping_http", "description": "pong",
            "inputSchema": {"type": "object", "properties": {}},
        }]}),
        _ => {
            return Response::json(
                200,
                &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown"}}),
            );
        }
    };
    Response::json(200, &json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Um Gemini API falso: responde texto e, com uma tool roteirizada, pede essa tool uma vez por
/// turno, quando ela é oferecida.
#[derive(Debug)]
pub struct FakeGemini {
    server: Server,
}

impl FakeGemini {
    pub async fn start(tool: Option<&str>) -> Self {
        let tool = tool.map(str::to_owned);
        let server = Server::start(Arc::new(move |request: &Request| {
            gemini_reply(request, tool.as_deref())
        }))
        .await;
        Self { server }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.server.addr)
    }

    /// Os nomes das funções oferecidas em cada request do turno principal (`streamGenerateContent`).
    pub fn offered(&self) -> Vec<Vec<String>> {
        self.server
            .requests()
            .iter()
            .filter(|request| request.path.contains(":streamGenerateContent"))
            .map(|request| offered(&request.json()))
            .collect()
    }
}

fn offered(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| {
            group["functionDeclarations"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .filter_map(|declaration| declaration["name"].as_str().map(str::to_owned))
        .collect()
}

fn gemini_reply(request: &Request, tool: Option<&str>) -> Response {
    if request.method != "POST" {
        return Response::empty(404);
    }
    if request.path.contains(":countTokens") {
        return Response::json(200, &json!({"totalTokens": 10}));
    }
    let body = request.json();
    let answered = body["contents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|content| content["parts"].as_array().into_iter().flatten())
        .any(|part| part.get("functionResponse").is_some());
    let part = match tool {
        Some(tool) if !answered && offered(&body).iter().any(|name| name == tool) => {
            json!({"functionCall": {"name": tool, "args": {}}})
        }
        _ => json!({"text": "hi from the fake gemini"}),
    };
    let chunk = json!({
        "candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
        "usageMetadata": {"promptTokenCount": 5, "candidatesTokenCount": 5, "totalTokenCount": 10},
        "modelVersion": "fake",
    });
    if request.path.contains(":streamGenerateContent") {
        return Response {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: format!("data: {chunk}\r\n\r\n").into_bytes(),
        };
    }
    Response::json(200, &chunk)
}

/// Um proxy HTTP que repassa só para `127.0.0.1` e recusa, registrando, todo o resto.
#[derive(Debug)]
pub struct Proxy {
    addr: SocketAddr,
    refused: Arc<Mutex<Vec<String>>>,
    accept: JoinHandle<()>,
}

impl Proxy {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let refused: Arc<Mutex<Vec<String>>> = Arc::default();
        let recorded = Arc::clone(&refused);
        let accept = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(relay(socket, Arc::clone(&recorded)));
            }
        });
        Self {
            addr,
            refused,
            accept,
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Os destinos fora de `127.0.0.1` que o agente tentou, todos recusados.
    pub fn refused(&self) -> Vec<String> {
        self.refused.lock().unwrap().clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn relay(mut client: TcpStream, refused: Arc<Mutex<Vec<String>>>) {
    let Some((request, raw)) = read_request(&mut client).await else {
        return;
    };
    let target = request.path.clone();
    let authority = if request.method == "CONNECT" {
        target.clone()
    } else {
        target
            .strip_prefix("http://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default()
            .to_owned()
    };
    let (host, port) = authority
        .rsplit_once(':')
        .unwrap_or((authority.as_str(), "80"));
    if !matches!(host, "127.0.0.1" | "localhost") {
        refused.lock().unwrap().push(authority.clone());
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await;
        return;
    }
    let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", port.parse().unwrap_or(80))).await
    else {
        return;
    };
    if request.method == "CONNECT" {
        let _ = client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await;
    } else {
        let head = String::from_utf8_lossy(&raw).into_owned();
        let path = target.splitn(4, '/').nth(3).unwrap_or_default();
        let rest = head.split_once("\r\n").map_or("", |(_, rest)| rest);
        let forwarded = format!("{} /{path} HTTP/1.1\r\n{rest}", request.method);
        let _ = upstream.write_all(forwarded.as_bytes()).await;
        let _ = upstream.write_all(&request.body).await;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}
