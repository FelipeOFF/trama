//! O servidor falso por Streamable HTTP: o serviço do `rmcp`, nas duas revisões do protocolo,
//! atrás de uma frente que grava cada request e responde 401 quando o roteiro pede.
//!
//! O servidor escuta numa porta livre de `127.0.0.1`, que ele grava em `port` no diretório, e sai
//! quando o stdin fecha, como o servidor por stdio.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use http::header::WWW_AUTHENTICATE;
use http::{Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

use crate::{Fake, Script, publish, record};

type Body = BoxBody<Bytes, Infallible>;

/// A frente do serviço do `rmcp`: grava o request e confere os headers que o roteiro pede.
#[derive(Clone)]
struct Front {
    dir: PathBuf,
    script: Arc<Script>,
    service: StreamableHttpService<Fake, LocalSessionManager>,
    port: u16,
}

impl Front {
    async fn answer(&self, request: Request<Incoming>) -> Response<Body> {
        let headers: Map<String, Value> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
                (name.as_str().to_owned(), Value::String(value))
            })
            .collect();
        record(
            &self.dir.join("requests.jsonl"),
            &json!({"method": request.method().as_str(), "headers": headers}),
        );
        if self.script.oauth {
            return unauthorized(&format!(
                "Bearer resource_metadata=\"http://127.0.0.1:{}/.well-known/oauth-protected-resource\"",
                self.port
            ));
        }
        let refused = self.script.require_headers.iter().any(|(name, value)| {
            request
                .headers()
                .get(name)
                .is_none_or(|sent| sent.as_bytes() != value.as_bytes())
        });
        if refused {
            return unauthorized("Bearer error=\"invalid_token\"");
        }
        self.service.handle(request).await
    }
}

fn unauthorized(challenge: &str) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from_static(b"unauthorized")).boxed());
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    if let Ok(challenge) = challenge.parse() {
        response.headers_mut().insert(WWW_AUTHENTICATE, challenge);
    }
    response
}

/// Escuta até o stdin fechar.
pub async fn serve(dir: PathBuf, script: Script) -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let fake = Fake {
        dir: dir.clone(),
        script: script.clone(),
    };
    let service = StreamableHttpService::new(
        move || Ok(fake.clone()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );
    let front = Front {
        dir: dir.clone(),
        script: Arc::new(script),
        service,
        port,
    };
    publish(&dir, "port", &port.to_string());
    tokio::select! {
        accepted = accept(&listener, &front) => accepted,
        () = stdin_closed() => Ok(()),
    }
}

async fn accept(listener: &TcpListener, front: &Front) -> Result<(), String> {
    loop {
        let (stream, _) = listener.accept().await.map_err(|error| error.to_string())?;
        let front = front.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| {
                let front = front.clone();
                async move { Ok::<_, Infallible>(front.answer(request).await) }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

async fn stdin_closed() {
    let mut stdin = tokio::io::stdin();
    let mut buffer = [0; 64];
    while matches!(stdin.read(&mut buffer).await, Ok(read) if read > 0) {}
}
