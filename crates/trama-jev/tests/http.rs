//! O cliente sobre HTTP de verdade, contra um System One falso em `127.0.0.1`: o request que
//! chega, a resposta lida e as falhas de status e de conexão. Nenhum request vai para a `TypeSafe`.

// Testes ficam fora da cobertura; falhas de asserção encerram o teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use trama_jev::{
    CallAction, CompactOptions, HttpTransport, JevClient, JevClientOptions, JevError, Message,
    compact_messages,
};

/// Um request que chegou ao servidor falso.
#[derive(Debug, Clone)]
struct Heard {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Heard {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// O que o servidor responde a cada request.
#[derive(Clone)]
enum Reply {
    /// `noul` para as perguntas `call_*` e `result_*`.
    Answers {
        call: f64,
        result: f64,
    },
    Status(u16, String),
}

async fn read_request(stream: &mut TcpStream) -> Heard {
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut chunk).await.unwrap();
        raw.extend_from_slice(&chunk[..read]);
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8(raw[..head_end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap().to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(key, value)| (key.to_ascii_lowercase(), value.to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key == "content-length")
        .map_or(0, |(_, value)| value.parse().unwrap());
    while raw.len() < head_end + length {
        let read = stream.read(&mut chunk).await.unwrap();
        raw.extend_from_slice(&chunk[..read]);
    }
    let body = serde_json::from_slice(&raw[head_end..head_end + length]).unwrap();
    Heard {
        request_line,
        headers,
        body,
    }
}

fn answer(reply: &Reply, body: &Value) -> (u16, String) {
    match reply {
        Reply::Status(status, text) => (*status, text.clone()),
        Reply::Answers { call, result } => {
            let answers: Map<String, Value> = body["questions"]
                .as_object()
                .unwrap()
                .keys()
                .map(|name| {
                    let noul = if name.starts_with("call_") {
                        call
                    } else {
                        result
                    };
                    (name.clone(), json!({ "type": "noul", "noul": noul }))
                })
                .collect();
            (
                200,
                json!({ "model": "jev-test", "answers": answers }).to_string(),
            )
        }
    }
}

/// Sobe o servidor falso; cada conexão recebe um request e a mesma resposta roteirizada.
async fn serve(reply: Reply) -> (String, Arc<Mutex<Vec<Heard>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&heard);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            let (status, text) = answer(&reply, &request.body);
            log.lock().unwrap().push(request);
            let response = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (url, heard)
}

fn transcript() -> Vec<Message> {
    serde_json::from_value(json!([
        { "role": "user", "text": "Fix the failing test.", "toolUses": [] },
        { "role": "assistant", "text": "", "toolUses": [
            { "tool_use_id": "toolu_1", "tool": "Read", "input": { "file_path": "src/a.ts" } }
        ] },
        { "role": "user", "text": "", "toolUses": [], "toolResults": [
            { "tool_use_id": "toolu_1", "text": "export const a = 1;\n".repeat(50) }
        ] },
        { "role": "assistant", "text": "a.ts is fine.", "toolUses": [] },
        { "role": "user", "text": "go ahead", "toolUses": [] }
    ]))
    .unwrap()
}

fn client(url: &str) -> JevClientOptions {
    JevClientOptions {
        api_key: Some("test-key".to_owned()),
        model: None,
        base_url: Some(url.to_owned()),
    }
}

fn options() -> CompactOptions {
    CompactOptions {
        preserve_recent_messages: Some(1.0),
        ..CompactOptions::default()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn compaction_posts_the_state_and_questions_with_the_bearer_key() {
    let (url, heard) = serve(Reply::Answers {
        call: 0.9,
        result: 0.1,
    })
    .await;

    let result = compact_messages(
        &transcript(),
        client(&url),
        &options(),
        HttpTransport::default(),
    )
    .await
    .unwrap();

    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 1);
    let request = &heard[0];
    assert_eq!(request.request_line, "POST /v1/systemone HTTP/1.1");
    assert_eq!(request.header("authorization"), Some("Bearer test-key"));
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.body["model"], "jev-latest");
    assert_eq!(
        request.body["state"]["goal"],
        "Fix the failing test.\ngo ahead"
    );
    let questions: Vec<&String> = request.body["questions"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(questions, ["call_t1", "result_t1"]);
    assert_eq!(result.decisions[0].action, CallAction::DropResult);
    let kept = result.messages[2].tool_results.as_ref().unwrap()[0]
        .text
        .clone();
    assert!(kept.ends_with(
        "[fast-jev-compaction truncated 700 chars of this tool result; re-run the tool if needed]"
    ));
    assert!(result.reduction_ratio() > 0.5);
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_request_keeps_its_status_and_the_start_of_the_body() {
    let (url, _) = serve(Reply::Status(429, "x".repeat(300))).await;
    let transport = HttpTransport::new(reqwest::Client::new());

    let error = JevClient::new(client(&url), transport)
        .ask_json(&json!("state"), &json!({}))
        .await
        .unwrap_err();

    assert_eq!(
        error,
        JevError::Status {
            status: 429,
            body: "x".repeat(200)
        }
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_closed_port_is_a_transport_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    drop(listener);

    let error = JevClient::new(client(&url), HttpTransport::default())
        .ask_json(&json!("state"), &json!({}))
        .await
        .unwrap_err();

    assert!(matches!(error, JevError::Transport(_)), "{error:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn without_a_key_nothing_is_sent() {
    let (url, heard) = serve(Reply::Answers {
        call: 1.0,
        result: 1.0,
    })
    .await;
    let keyless = JevClientOptions {
        api_key: Some(String::new()),
        ..client(&url)
    };

    let error = compact_messages(&transcript(), keyless, &options(), HttpTransport::default())
        .await
        .unwrap_err();

    assert_eq!(error, JevError::MissingApiKey);
    assert!(heard.lock().unwrap().is_empty());
}
