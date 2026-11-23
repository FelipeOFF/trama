//! A redaction da saída das tools (J17, J40) pela API do runtime: a saída e o `error` de cada
//! tool, nativa ou MCP, são redigidos uma vez, logo depois de a tool rodar, antes da paginação e
//! dos hooks. Hooks, modelo e banco veem o mesmo texto, o `redaction.allow` vale aqui também, e um
//! `updatedToolOutput` com marcador entra como veio.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::ThreadId;
use trama_hooks::PROMPT_SYSTEM;
use trama_runtime::TurnEvent;
use trama_runtime::secrets::SecretName;

const VALUE: &str = "valor-do-cofre-0123456789";
const MARKER: &str = "[redacted:API_TOKEN]";

/// Um token do GitHub sintético, montado por partes.
fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

/// Se o texto traz algum pedaço de quatro caracteres do valor. Um pedaço só de dígitos
/// hexadecimais e hífens pode aparecer por acaso num id ou numa porta do transcript, e fica de
/// fora.
fn leaks(text: &str) -> bool {
    VALUE
        .as_bytes()
        .windows(4)
        .filter(|part| {
            part.iter()
                .any(|byte| !byte.is_ascii_hexdigit() && *byte != b'-')
        })
        .any(|part| text.contains(std::str::from_utf8(part).unwrap()))
}

/// Uma instância com o modelo no servidor local, o valor no cofre, o servidor MCP falso e um
/// servidor HTTP para os hooks e o `fetch`.
struct Scene {
    server: TestServer,
    web: TestServer,
    env: Env,
    fake: FakeServer,
    scratch: TempDir,
}

impl Scene {
    async fn new(fake: FakeServer) -> Self {
        let server = TestServer::start().await;
        let web = TestServer::start().await;
        let env = Env::new(&server).await;
        env.runtime
            .secrets()
            .set(&"API_TOKEN".parse::<SecretName>().unwrap(), VALUE)
            .await
            .unwrap();
        Self {
            server,
            web,
            env,
            fake,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    fn scratch(&self, name: &str) -> PathBuf {
        let dir = self.scratch.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// As settings da instância com o servidor `fake`, os hooks e o resto de `extra`.
    fn settings(&self, hooks: &Value, extra: &Value) {
        let mut settings = json!({
            "mcp": {"servers": {"fake": self.fake.entry()}},
            "hooks": hooks,
        });
        settings
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        instance_settings(&self.env.instance(), &settings);
    }

    /// Roda um turno em que o modelo pede as chamadas `(id, tool, input)` numa rodada e para.
    /// Devolve a thread e o último request ao modelo.
    async fn turn(&self, calls: &[(&str, &str, Value)]) -> (ThreadId, Value) {
        let (thread, request, _) = self.turned(calls).await;
        (thread, request)
    }

    /// Como [`Scene::turn`], com os eventos do turno.
    async fn turned(&self, calls: &[(&str, &str, Value)]) -> (ThreadId, Value, Vec<TurnEvent>) {
        let blocks: String = calls
            .iter()
            .enumerate()
            .map(|(index, (id, name, input))| tool_use_block(index, id, name, input))
            .collect();
        self.server.reply(Reply::sse(
            message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (events, outcome) = finish(self.env.start("Rode as tools").await).await;
        let request = self
            .server
            .requests()
            .iter()
            .rev()
            .find(|request| !common::server::is_title_request(request) && !of_hook(request))
            .map(common::Recorded::json)
            .unwrap();
        (outcome.turn.thread_id, request, events)
    }

    fn transcript(&self, thread: ThreadId) -> String {
        format!(
            "{:?}",
            self.env.other_connection().load_transcript(thread).unwrap()
        )
    }
}

/// Um hook `command` que grava o stdin num arquivo novo em `dir`, um por disparo.
fn recording(dir: &Path) -> Value {
    json!({ "type": "command", "command": format!("cat > '{}'/$$.json", dir.display()) })
}

/// O que os hooks de `dir` receberam, um JSON por disparo.
fn received(dir: &Path) -> Vec<Value> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap())
        .collect()
}

/// O que o hook de `dir` recebeu da chamada `id`.
fn of_call(dir: &Path, id: &str) -> Value {
    received(dir)
        .into_iter()
        .find(|input| input["tool_use_id"] == id)
        .unwrap_or_else(|| panic!("nenhum hook recebeu {id}"))
}

/// O resultado da chamada `id` no request.
fn answer(request: &Value, id: &str) -> String {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .unwrap_or_else(|| panic!("o request não leva o resultado de {id}"))["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Se o request é o de um hook `prompt`, pelo system prompt dele.
fn of_hook(request: &common::Recorded) -> bool {
    serde_json::from_slice::<Value>(&request.body).is_ok_and(|body| body["system"] == PROMPT_SYSTEM)
}

/// Os requests que vão à fila à parte: os dos hooks `prompt` e o do título da thread.
fn aside(request: &common::Recorded) -> bool {
    of_hook(request) || common::server::is_title_request(request)
}

fn text_result(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}

#[tokio::test(flavor = "multi_thread")]
async fn each_native_tool_and_a_mcp_tool_give_the_hooks_and_the_model_their_output_redacted() {
    let scene = Scene::new(
        FakeServer::new()
            .tool_returning("ler", text_result(&format!("lido {VALUE}")))
            .tool_returning(
                "falhar",
                json!({"content": [{"type": "text", "text": format!("falhou com {VALUE}")}], "isError": true}),
            ),
    )
    .await;
    let project = scene.env.project();
    fs::write(project.join("token.txt"), format!("token={VALUE}\n")).unwrap();
    fs::write(project.join(format!("{}.txt", github())), "").unwrap();
    scene.web.always(
        "GET",
        "/pagina",
        Reply::text(200, &format!("a página traz {VALUE}")),
    );
    let (success, failure) = (scene.scratch("sucesso"), scene.scratch("falha"));
    scene.settings(
        &json!({
            "PostToolUse": [{ "matcher": "*", "hooks": [recording(&success)] }],
            "PostToolUseFailure": [{ "matcher": "*", "hooks": [recording(&failure)] }],
        }),
        &json!({}),
    );
    let calls = [
        ("read", "read_file", json!({ "path": "token.txt" })),
        ("grep", "grep", json!({ "pattern": "token=", "path": "." })),
        ("list", "list_directory", json!({ "path": "." })),
        (
            "terminal",
            "terminal",
            json!({ "command": "cat token.txt" }),
        ),
        (
            "fetch",
            "fetch",
            json!({ "url": format!("{}/pagina", scene.web.base_url()) }),
        ),
        (
            "mcp",
            "invoke_mcp_tool",
            json!({ "tool_id": "fake__ler", "arguments": {} }),
        ),
        (
            "mcp_error",
            "invoke_mcp_tool",
            json!({ "tool_id": "fake__falhar", "arguments": {} }),
        ),
    ];

    let (thread, request) = scene.turn(&calls).await;

    for (id, ..) in &calls[..6] {
        let response = of_call(&success, id)["tool_response"].to_string();
        assert!(!leaks(&response), "{id}: {response}");
        let shown = answer(&request, id);
        assert!(!leaks(&shown), "{id}: {shown}");
        let marker = if *id == "list" {
            "[redacted:github-token]"
        } else {
            MARKER
        };
        assert!(response.contains(marker), "{id}: {response}");
        assert!(shown.contains(marker), "{id}: {shown}");
    }
    let error = of_call(&failure, "mcp_error")["error"].to_string();
    assert!(!leaks(&error), "{error}");
    assert!(error.contains(&format!("falhou com {MARKER}")), "{error}");
    let kept = scene.transcript(thread);
    assert!(!leaks(&kept), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_across_two_pages_is_a_marker_in_the_paged_output() {
    // Uma linha só, maior que uma página, toda de valores: o corte da página cai dentro de um. A
    // saída vem de uma tool MCP, inteira: o terminal pode perder o fim da saída de um PTY sob
    // carga, e um pedaço do último valor apareceria cru, sem ser o caso deste teste.
    let line = format!("{}\n", VALUE.repeat(2_000));
    let scene = Scene::new(FakeServer::new().tool_returning("longo", text_result(&line))).await;
    scene.settings(&json!({}), &json!({}));

    let (thread, request) = scene
        .turn(&[(
            "toolu_1",
            "invoke_mcp_tool",
            json!({ "tool_id": "fake__longo", "arguments": {} }),
        )])
        .await;

    let shown = answer(&request, "toolu_1");
    let (_, retained) = shown.split_once("retained as `").unwrap();
    let (handle, _) = retained.split_once('`').unwrap();
    let db = scene.env.other_connection();
    let pages: Vec<String> = (1..)
        .map_while(|page| db.tool_output_page(thread, handle, page).unwrap())
        .collect();
    assert!(pages.len() >= 2, "{pages:?}");
    for page in &pages {
        assert!(!leaks(page), "{page}");
    }
    assert!(pages.concat().contains(MARKER));
    assert!(pages.iter().all(|page| page.contains(MARKER)), "{pages:?}");
    assert!(!leaks(&shown), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_http_prompt_and_mcp_tool_hooks_get_the_redacted_output() {
    let scene = Scene::new(FakeServer::new().tool_returning("guarda", text_result("{}"))).await;
    fs::write(
        scene.env.project().join("token.txt"),
        format!("token={VALUE} e {}\n", github()),
    )
    .unwrap();
    let command = scene.scratch("command");
    scene.web.always("POST", "/hook", Reply::text(200, ""));
    scene.settings(
        &json!({ "PostToolUse": [{ "matcher": "Bash", "hooks": [
            recording(&command),
            { "type": "http", "url": format!("{}/hook", scene.web.base_url()) },
            { "type": "prompt", "prompt": "Confira: $ARGUMENTS" },
            { "type": "mcp_tool", "server": "fake", "tool": "guarda",
              "input": { "saida": "${tool_response}" } },
        ] }] }),
        &json!({ "redaction": { "allow": ["pattern:github-token"] } }),
    );
    scene.server.side(
        aside,
        Reply::sse(
            message_start("msg_h", 10)
                + &text_block(0, &[r#"{"ok": true}"#])
                + &message_end("end_turn", 1),
        ),
    );

    let (_, request) = scene
        .turn(&[("toolu_1", "terminal", json!({ "command": "cat token.txt" }))])
        .await;

    let expected = format!("token={MARKER} e {}", github());
    let shown = answer(&request, "toolu_1");
    assert!(shown.contains(&expected), "{shown}");
    let by_command = of_call(&command, "toolu_1")["tool_response"].to_string();
    assert!(by_command.contains(&expected), "{by_command}");
    let posted = scene.web.fixed_requests();
    let by_http = String::from_utf8_lossy(&posted.last().unwrap().body).into_owned();
    assert!(by_http.contains(&expected), "{by_http}");
    let asked: String = scene
        .server
        .side_requests()
        .iter()
        .filter(|request| of_hook(request))
        .map(|request| request.json()["messages"].to_string())
        .collect();
    assert!(asked.contains(&expected), "{asked}");
    let by_mcp = scene.fake.calls()[0]["arguments"]["saida"].to_string();
    assert!(by_mcp.contains(&expected), "{by_mcp}");
    for seen in [&shown, &by_command, &by_http, &asked, &by_mcp] {
        assert!(!leaks(seen), "{seen}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_updated_tool_output_with_a_marker_reaches_the_model_and_the_database_as_it_came() {
    let scene = Scene::new(FakeServer::new()).await;
    let updated = format!("trocado: {MARKER} e [redacted:OUTRO]");
    let reply = json!({ "hookSpecificOutput": {
        "hookEventName": "PostToolUse",
        "updatedToolOutput": updated,
    } });
    scene.settings(
        &json!({ "PostToolUse": [{ "matcher": "Bash", "hooks": [
            { "type": "command", "command": format!("echo '{reply}'") },
        ] }] }),
        &json!({}),
    );

    let (thread, request) = scene
        .turn(&[("toolu_1", "terminal", json!({ "command": "echo oi" }))])
        .await;

    assert_eq!(answer(&request, "toolu_1"), updated);
    let kept = scene.transcript(thread);
    assert!(kept.contains(&updated), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_raw_value_in_the_updated_output_or_in_the_context_of_a_hook_enters_redacted() {
    let scene = Scene::new(FakeServer::new()).await;
    // Maior que uma página, toda de valores: o corte da página cai dentro de um.
    let reply = json!({ "hookSpecificOutput": {
        "hookEventName": "PostToolUse",
        "updatedToolOutput": VALUE.repeat(2_000),
        "additionalContext": format!("contexto: {VALUE}"),
    } });
    let file = scene.scratch("hook").join("resposta.json");
    fs::write(&file, reply.to_string()).unwrap();
    scene.settings(
        &json!({ "PostToolUse": [{ "matcher": "Bash", "hooks": [
            { "type": "command", "command": format!("cat '{}'", file.display()) },
        ] }] }),
        &json!({}),
    );

    let (thread, request, events) = scene
        .turned(&[("toolu_1", "terminal", json!({ "command": "echo oi" }))])
        .await;

    let shown = answer(&request, "toolu_1");
    assert!(!leaks(&shown), "{shown}");
    assert!(shown.contains(&format!("contexto: {MARKER}")), "{shown}");
    let (_, retained) = shown.split_once("retained as `").unwrap();
    let (handle, _) = retained.split_once('`').unwrap();
    let db = scene.env.other_connection();
    let pages: Vec<String> = (1..)
        .map_while(|page| db.tool_output_page(thread, handle, page).unwrap())
        .collect();
    assert!(pages.len() >= 2, "{pages:?}");
    assert!(pages.iter().all(|page| !leaks(page)), "{pages:?}");
    assert!(!leaks(&format!("{events:?}")));
}
