//! O retorno do navegador no login do ChatGPT: um servidor HTTP mínimo em `127.0.0.1`, na
//! primeira porta da lista que abrir, que recebe o code do emissor e atende `GET /cancel`.
//!
//! Como na referência, uma porta ocupada recebe um `GET /cancel`, que encerra o login anterior
//! que estiver nela, e a porta é tentada de novo, até 10 vezes, com 200 ms entre as tentativas;
//! depois disso vale a próxima porta.

use std::collections::HashMap;
use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::LoginError;

/// O caminho do retorno, no `redirect_uri`.
pub(crate) const CALLBACK_PATH: &str = "/auth/callback";

/// Quantas vezes uma porta ocupada é tentada.
const BIND_ATTEMPTS: u32 = 10;

/// A espera entre as tentativas numa porta ocupada.
const BIND_PAUSE: Duration = Duration::from_millis(200);

/// Quanto o pedido de cancelamento ao login anterior espera.
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);

/// Quanto uma conexão tem para mandar o request; o navegador abre conexões que nunca usa.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// O maior cabeçalho de request aceito.
const MAX_HEAD: usize = 16 * 1024;

/// O servidor do retorno, ouvindo numa porta.
pub(crate) struct Callback {
    listener: TcpListener,
    port: u16,
}

/// O que o navegador trouxe de volta do emissor, com o `state` certo.
pub(crate) enum Returned {
    /// O code da autorização.
    Code(String),
    /// O emissor voltou com um erro OAuth, ou sem o code.
    Error {
        error: String,
        description: Option<String>,
    },
}

impl Callback {
    /// Abre o servidor na primeira das `ports` que abrir.
    pub(crate) async fn bind(ports: &[u16]) -> Result<Self, LoginError> {
        let mut failures = Vec::new();
        for &port in ports {
            match bind_port(port).await {
                Ok(listener) => return Ok(Callback { listener, port }),
                Err(error) => failures.push(format!("porta {port}: {error}")),
            }
        }
        Err(LoginError::Callback(failures.join("; ")))
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// Espera o navegador voltar com o `state` pedido. Um `state` diferente aborta; um
    /// `GET /cancel` ou o `cancel` encerram como cancelado. A porta fecha quando o retorno chega.
    pub(crate) async fn wait(
        self,
        state: &str,
        cancel: &CancellationToken,
    ) -> Result<Returned, LoginError> {
        let (sender, mut results) = mpsc::channel(4);
        let state: Arc<str> = state.into();
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Err(LoginError::Cancelled),
                Some(result) = results.recv() => return result,
                accepted = self.listener.accept() => {
                    if let Ok((socket, _)) = accepted {
                        tokio::spawn(answer(socket, state.clone(), sender.clone()));
                    }
                }
            }
        }
    }
}

/// Abre a porta, pedindo ao login anterior que a solte enquanto ela estiver ocupada.
async fn bind_port(port: u16) -> io::Result<TcpListener> {
    let mut in_use = None;
    for _ in 0..BIND_ATTEMPTS {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                cancel_previous(port).await;
                in_use = Some(error);
                tokio::time::sleep(BIND_PAUSE).await;
            }
            Err(error) => return Err(error),
        }
    }
    Err(in_use.expect("houve ao menos uma tentativa"))
}

/// Manda `GET /cancel` a quem ocupa a porta. Quem não for um login simplesmente não solta.
async fn cancel_previous(port: u16) {
    let cancel = async {
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        let request =
            format!("GET /cancel HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await?;
        let mut answer = [0; 64];
        socket.read(&mut answer).await
    };
    let _ = tokio::time::timeout(CANCEL_TIMEOUT, cancel).await;
}

/// Atende uma conexão: responde ao navegador e, quando é o retorno ou o cancelamento, manda o
/// resultado ao login.
async fn answer(
    mut socket: TcpStream,
    state: Arc<str>,
    results: mpsc::Sender<Result<Returned, LoginError>>,
) {
    let Ok(Some(target)) = tokio::time::timeout(READ_TIMEOUT, read_target(&mut socket)).await
    else {
        return;
    };
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let (status, page, result) = match path {
        "/cancel" => (
            200,
            "O login do Trama foi cancelado.".to_owned(),
            Some(Err(LoginError::Cancelled)),
        ),
        CALLBACK_PATH => returned(query, &state),
        _ => (404, "Não encontrado.".to_owned(), None),
    };
    let reason = if status == 200 { "OK" } else { "Error" };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/plain; charset=utf-8\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{page}",
        page.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
    if let Some(result) = result {
        let _ = results.send(result).await;
    }
}

/// O que o retorno do emissor diz, a página para o navegador e o resultado para o login.
fn returned(query: &str, state: &str) -> (u16, String, Option<Result<Returned, LoginError>>) {
    let mut params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    if params.get("state").map(String::as_str) != Some(state) {
        return (
            400,
            "O retorno do login não confere com o pedido. Volte ao Trama e entre de novo."
                .to_owned(),
            Some(Err(LoginError::StateMismatch)),
        );
    }
    if let Some(error) = params.remove("error") {
        let description = params.remove("error_description");
        let page = format!(
            "O login não foi concluído: {}. Volte ao Trama.",
            description.as_deref().unwrap_or(&error)
        );
        return (200, page, Some(Ok(Returned::Error { error, description })));
    }
    match params.remove("code") {
        Some(code) => (
            200,
            "Login concluído. Pode fechar esta aba e voltar ao Trama.".to_owned(),
            Some(Ok(Returned::Code(code))),
        ),
        None => (
            400,
            "O retorno do login veio sem o code. Volte ao Trama e entre de novo.".to_owned(),
            Some(Ok(Returned::Error {
                error: "missing_code".to_owned(),
                description: Some("o retorno veio sem o code".to_owned()),
            })),
        ),
    }
}

/// O alvo do request (`/caminho?query`), lido do cabeçalho.
async fn read_target(socket: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        if head.len() > MAX_HEAD {
            return None;
        }
        let mut chunk = [0; 1024];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        head.extend_from_slice(&chunk[..read]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut start = head.lines().next()?.split(' ');
    let _method = start.next()?;
    start.next().map(str::to_owned)
}
