//! O request de um hook `http` (I03, I17 do grill do M4b; `docs/research/m4b-claude-code-hooks.md`
//! §3.4).
//!
//! A entrada vai no corpo de um POST, com `Content-Type: application/json`, e a resposta vale como
//! a saída de um `command`: um 2xx vazio é o exit 0 sem saída, e um 2xx com um objeto JSON é o
//! exit 0 com esse JSON no stdout. Um 2xx com outro corpo, outro status e uma falha de conexão são
//! falhas do hook. O request não segue redirects: o destino é a URL declarada.
//!
//! Os valores dos `headers` expandem `$NOME` e `${NOME}` só das variáveis do `allowedEnvVars` que
//! o `httpHookAllowedEnvVars` deixa; as outras viram vazio. O `Content-Length` e o
//! `Transfer-Encoding` dos `headers` ficam de fora, e as quebras de linha dos valores somem, para
//! uma variável não inventar outro header. Uma URL fora do `allowedHttpHookUrls` não recebe nada e
//! conta como falha do hook.

use std::error::Error as _;
use std::ffi::OsString;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use regex::{Captures, Regex};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, redirect};
use tokio_util::sync::CancellationToken;

use crate::hook::Http;
use crate::outcome::Reply;
use crate::policy::HttpPolicy;

/// Os headers que o hook não escolhe: quem diz o tamanho do corpo é o cliente.
const IGNORED: [&str; 2] = ["content-length", "transfer-encoding"];

/// Um `$NOME` ou um `${NOME}` no valor de um header.
static VARIABLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)").ok());

/// O cliente HTTP dos hooks de um motor, criado no primeiro hook `http`.
#[derive(Debug, Default)]
pub struct Lazy(OnceLock<Result<Client, String>>);

impl Lazy {
    fn client(&self) -> Result<&Client, &str> {
        self.0
            .get_or_init(|| {
                Client::builder()
                    .redirect(redirect::Policy::none())
                    .build()
                    .map_err(|error| reason(&error))
            })
            .as_ref()
            .map_err(String::as_str)
    }
}

/// O que um request de hook leva: a entrada, o ambiente de onde vêm as variáveis dos headers e
/// o que as settings deixam o hook fazer.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    pub input: &'a [u8],
    pub environment: &'a [(OsString, OsString)],
    pub policy: &'a HttpPolicy,
}

/// Manda a entrada ao hook e lê a resposta, até o prazo vencer ou o evento ser cancelado.
pub async fn run(
    client: &Lazy,
    http: &Http,
    call: Call<'_>,
    limit: Option<Duration>,
    cancel: &CancellationToken,
) -> Reply {
    let deadline = async {
        match limit {
            Some(limit) => tokio::time::sleep(limit).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        reply = send(client, http, call) => reply,
        () = deadline => Reply::TimedOut(format!(
            "passou de {} s e foi cancelado",
            limit.unwrap_or_default().as_secs_f64()
        )),
        () = cancel.cancelled() => Reply::Interrupted,
    }
}

async fn send(client: &Lazy, http: &Http, call: Call<'_>) -> Reply {
    if !call.policy.allows_url(&http.url) {
        return Reply::Failed(
            "a URL não casa com nenhum padrão do `allowedHttpHookUrls`".to_owned(),
        );
    }
    let client = match client.client() {
        Ok(client) => client,
        Err(error) => return Reply::Failed(format!("o cliente HTTP não começou: {error}")),
    };
    let headers = match headers(http, call) {
        Ok(headers) => headers,
        Err(error) => return Reply::Failed(error),
    };
    let sent = client
        .post(&http.url)
        .headers(headers)
        .body(call.input.to_vec())
        .send()
        .await;
    let response = match sent {
        Ok(response) => response,
        Err(error) => return Reply::Failed(format!("não conectou: {}", reason(&error))),
    };
    let status = response.status();
    let body = match response.bytes().await {
        Ok(body) => String::from_utf8_lossy(&body).into_owned(),
        Err(error) => return Reply::Failed(format!("a resposta caiu: {}", reason(&error))),
    };
    if !status.is_success() {
        return Reply::Failed(format!("respondeu com o status {}", status.as_u16()));
    }
    answer(body)
}

/// A resposta 2xx como a saída de um `command` com exit 0: vazia ou um objeto JSON; outro corpo é
/// uma falha, e o texto dele não chega a ninguém.
fn answer(body: String) -> Reply {
    let trimmed = body.trim();
    if trimmed.is_empty() || (trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return Reply::Exited {
            code: 0,
            stdout: body,
            stderr: String::new(),
        };
    }
    Reply::Failed("respondeu com um corpo que não é um objeto JSON".to_owned())
}

/// Os headers do request: o `Content-Type` do JSON e os do hook por cima, com as variáveis
/// expandidas.
fn headers(http: &Http, call: Call<'_>) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    for (name, value) in &http.headers {
        if IGNORED
            .iter()
            .any(|ignored| name.eq_ignore_ascii_case(ignored))
        {
            continue;
        }
        let invalid = || format!("o header `{name}` não vale num request HTTP");
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
        let value = expand(value, http, call).replace(['\r', '\n', '\0'], "");
        let value = HeaderValue::from_str(&value).map_err(|_| invalid())?;
        headers.insert(name, value);
    }
    Ok(headers)
}

/// O valor com cada variável trocada pelo valor dela, quando o hook a lista e as settings a
/// deixam, ou por nada.
fn expand(value: &str, http: &Http, call: Call<'_>) -> String {
    let Some(variable) = VARIABLE.as_ref() else {
        return value.to_owned();
    };
    variable
        .replace_all(value, |captures: &Captures<'_>| {
            let name = captures
                .get(1)
                .or_else(|| captures.get(2))
                .map_or("", |name| name.as_str());
            let allowed = http.allowed_env_vars.iter().any(|allowed| allowed == name);
            if allowed && call.policy.allows_env_var(name) {
                lookup(name, call.environment).unwrap_or_default()
            } else {
                String::new()
            }
        })
        .into_owned()
}

/// O valor de uma variável que um header pode levar: por enquanto, só o do ambiente do hook. O
/// cofre de segredos (#97) entra aqui, depois do ambiente.
fn lookup(name: &str, environment: &[(OsString, OsString)]) -> Option<String> {
    environment
        .iter()
        .rev()
        .find(|(variable, _)| variable == name)
        .map(|(_, value)| value.to_string_lossy().into_owned())
}

/// O erro com as causas dele, numa linha.
fn reason(error: &reqwest::Error) -> String {
    let mut reason = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        reason.push_str(": ");
        reason.push_str(&cause.to_string());
        source = cause.source();
    }
    reason
}
