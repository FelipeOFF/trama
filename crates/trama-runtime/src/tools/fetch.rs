//! `fetch`: lê uma URL como Markdown (H12). Sem esquema, a URL vai por `https://`; os redirects
//! são seguidos, e uma resposta acima de 512 KiB é recusada. Como na referência, não há bloqueio
//! de endereço local nem privado (H13). A saída longa fica em páginas pelo executor das tools.

use std::error::Error;
use std::time::Duration;

use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, Response, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::{Tool, ToolContext, ToolFuture, ToolOutput, markdown, parse};

/// O maior corpo de resposta que o `fetch` lê.
const MAX_BODY: usize = 512 * 1024;

/// O User-Agent de um navegador, como a referência manda: alguns sites recusam clientes que não
/// parecem um.
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Quanto o `fetch` espera a conexão e cada pedaço da resposta.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Fetch;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    url: String,
}

impl Tool for Fetch {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "fetch".to_owned(),
            description: "Fetches a URL and returns the content as Markdown.\n\nLong output is \
                          retained and returned to the model as bounded pages; read the others \
                          with read_tool_output.\n\nResponses larger than 512 KiB are rejected; \
                          fetch a more specific URL, or use the terminal (e.g. `curl` piped \
                          through `jq` or `grep`) to query a large response precisely."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "The URL to fetch. Without a scheme, https:// is used.",
                    },
                },
                "required": ["url"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["url"].as_str().unwrap_or_default().to_owned()
    }

    fn run(&self, input: Value, _context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(fetch(input).await) })
    }
}

async fn fetch(input: Value) -> Result<String, String> {
    let input: Input = parse(input)?;
    let url = address(&input.url)?;
    let response = client()?
        .get(url.clone())
        .send()
        .await
        .map_err(|error| format!("`{url}` cannot be fetched: {}", reason(&error)))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("`{url}` answered HTTP {status}."));
    }
    let page = response.url().clone();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(media_type)
        .ok_or_else(|| format!("`{url}` answered without a Content-Type header."))?;
    let body = body(response, &url).await?;
    render(&content_type, &body, &page)
}

/// A URL pedida, com `https://` quando falta o esquema. Só `http` e `https` são aceitos.
fn address(raw: &str) -> Result<Url, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("The URL is empty.".to_owned());
    }
    let full = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let url = Url::parse(&full).map_err(|error| format!("`{full}` is not a valid URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "`{full}` is not an http or https URL; fetch only reads web pages."
        ));
    }
    Ok(url)
}

fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(PATIENCE)
        .read_timeout(PATIENCE)
        .build()
        .map_err(|error| format!("The HTTP client cannot start: {}", reason(&error)))
}

/// O corpo da resposta, lido até o limite.
async fn body(mut response: Response, url: &Url) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("The response from `{url}` broke off: {}", reason(&error)))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY {
            return Err(format!(
                "The response from `{url}` is larger than 512 KiB; fetch a more specific URL, or \
                 use the terminal (e.g. `curl` piped through `jq` or `grep`) to query it \
                 precisely."
            ));
        }
    }
    Ok(body)
}

/// O tipo da resposta sem os parâmetros, em minúsculas: `text/html` em `text/html; charset=…`.
fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// O corpo como o modelo o lê: HTML em Markdown, JSON num bloco de código e texto como veio.
fn render(content_type: &str, body: &[u8], page: &Url) -> Result<String, String> {
    let text = String::from_utf8_lossy(body);
    let shown = match content_type {
        "text/html" | "application/xhtml+xml" => markdown::convert(&text, Some(page))?,
        json if json == "application/json" || json.ends_with("+json") => {
            format!("```json\n{}\n```\n", text.trim_end())
        }
        _ if content_type.starts_with("text/") || is_text(body) => text.into_owned(),
        _ => {
            return Err(format!(
                "`{page}` answered `{content_type}`, which is not text; fetch only reads text \
                 and web pages."
            ));
        }
    };
    if shown.trim().is_empty() {
        return Ok(format!("`{page}` has no text content."));
    }
    Ok(shown)
}

/// Se o corpo de um tipo que não se diz texto é texto mesmo, como um `application/javascript`.
fn is_text(body: &[u8]) -> bool {
    std::str::from_utf8(body).is_ok_and(|text| !text.contains('\0'))
}

/// O erro com as causas, que o `reqwest` guarda fora da mensagem.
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
