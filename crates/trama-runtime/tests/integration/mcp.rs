//! O MCP do turno de provider pela API do runtime (I25, I26, I33 a I35): um servidor stdio
//! declarado em `mcp.servers` conecta quando o runtime começa a thread, e o modelo acha as tools
//! dele por `search_mcp_tools` e as chama por `invoke_mcp_tool`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, HttpFakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_runtime::TurnEvent;

fn done() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// O modelo chama a tool `name` com `input` e depois termina.
fn calls(server: &TestServer, name: &str, input: &Value) {
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    ));
    server.reply(done());
}

/// Os nomes das tools que o request de número `index` ofereceu.
fn offered(server: &TestServer, index: usize) -> Vec<String> {
    server.requests()[index].json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

/// O resultado de tool que o request de número `index` levou ao modelo, e se é erro.
fn result(server: &TestServer, index: usize) -> (String, bool) {
    let request = server.requests()[index].json();
    let block = &request["messages"].as_array().unwrap().last().unwrap()["content"][0];
    assert_eq!(block["tool_use_id"], "toolu_1");
    (
        block["content"].as_str().unwrap().to_owned(),
        block["is_error"].as_bool().unwrap(),
    )
}

/// As chaves em ordem alfabética, a mesma com e sem o `preserve_order` do `serde_json`, que a
/// mescla das features do workspace pode ligar.
fn echo_schema() -> Value {
    json!({
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "type": "object",
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_server_gives_the_model_the_search_and_invoke_tools() {
    let server = TestServer::start().await;
    server.reply(done());
    server.reply(done());
    let env = Env::new(&server).await;

    finish(env.start("Sem servidor").await).await;
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": fake.entry()}}}),
    );
    finish(env.start("Com servidor").await).await;

    let without = offered(&server, 0);
    let with = offered(&server, 1);
    assert!(
        !without.iter().any(|name| name.contains("mcp")),
        "{without:?}"
    );
    assert_eq!(
        with.iter()
            .filter(|name| name.contains("mcp"))
            .collect::<Vec<_>>(),
        ["search_mcp_tools", "invoke_mcp_tool"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_search_lists_the_tools_of_the_server_with_their_schema() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": "echo"}));
    let env = Env::new(&server).await;
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": fake.entry()}}}),
    );

    finish(env.start("Busque").await).await;

    let (content, is_error) = result(&server, 1);
    assert!(!is_error, "{content}");
    assert_eq!(
        content,
        "## Server `fake`\n\n\
         ### `fake__echo`\n\n\
         Echoes the text.\n\n\
         ```json\n\
         {\"properties\":{\"text\":{\"type\":\"string\"}},\"required\":[\"text\"],\"type\":\"object\"}\n\
         ```\n\n\
         Showing 1 of 1 matching tools. Only the tools shown with a JSON schema are ready for \
         invoke_mcp_tool. Never guess arguments: search a tool's exact ID to see its schema, or \
         narrow the query or filter by server."
    );
}

/// Um ambiente com o servidor falso declarado como `fake` nas settings da instância, com estas
/// outras chaves de `mcp`.
async fn declared(server: &TestServer, fake: &FakeServer, mcp: Value) -> Env {
    let env = Env::new(server).await;
    let mut settings = json!({"servers": {"fake": fake.entry()}});
    settings
        .as_object_mut()
        .unwrap()
        .extend(mcp.as_object().unwrap().clone());
    instance_settings(&env.instance(), &json!({ "mcp": settings }));
    env
}

/// Roda um turno em que o modelo chama `invoke_mcp_tool` com o id e os argumentos, e devolve o
/// resultado que ele recebeu.
async fn invoked(fake: &FakeServer, tool_id: &str, arguments: Value) -> (String, bool, Env) {
    let server = TestServer::start().await;
    let input = json!({"tool_id": tool_id, "arguments": arguments});
    calls(&server, "invoke_mcp_tool", &input);
    let env = declared(&server, fake, json!({})).await;
    finish(env.start("Chame").await).await;
    let (content, is_error) = result(&server, 1);
    (content, is_error, env)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_invokes_a_tool_and_reads_its_text_inside_a_fence() {
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());

    let (content, is_error, _env) = invoked(&fake, "fake__echo", json!({"text": "``oi``"})).await;

    assert!(!is_error, "{content}");
    assert_eq!(content, "```\n{\"text\":\"``oi``\"}\n```");
    assert_eq!(
        fake.calls(),
        [json!({"name": "echo", "arguments": {"text": "``oi``"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn arguments_outside_the_schema_are_refused_before_the_call() {
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());

    let (content, is_error, _env) = invoked(&fake, "fake__echo", json!({"text": 3})).await;

    assert!(is_error);
    assert_eq!(
        content,
        "Arguments for tool fake__echo do not match its schema at /text: 3 is not of type \
         \"string\""
    );
    assert_eq!(fake.calls(), Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn arguments_that_are_not_an_object_are_refused() {
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());

    let (content, is_error, _env) = invoked(&fake, "fake__echo", json!(["oi"])).await;

    assert!(is_error);
    assert_eq!(
        content,
        "MCP tools require structured JSON input: `arguments` must be a JSON object."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_tool_id_points_to_the_search() {
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());

    for tool_id in ["fake__nope", "outro__echo"] {
        let (content, is_error, _env) = invoked(&fake, tool_id, json!({})).await;

        assert!(is_error);
        assert_eq!(
            content,
            format!("Unknown tool ID {tool_id}. Use search_mcp_tools to find an available tool.")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_marked_as_error_says_the_server_returned_an_error() {
    let fake = FakeServer::new().tool_returning(
        "falha",
        json!({"content": [{"type": "text", "text": "deu ruim"}], "isError": true}),
    );

    let (content, is_error, _env) = invoked(&fake, "fake__falha", json!({})).await;

    assert!(is_error);
    assert_eq!(
        content,
        "MCP server returned an error:\n\n```\ndeu ruim\n```"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_content_comes_as_json_when_there_is_no_content() {
    let fake = FakeServer::new().tool_returning(
        "dados",
        json!({"content": [], "structuredContent": {"total": 2}}),
    );

    let (content, is_error, _env) = invoked(&fake, "fake__dados", json!({})).await;

    assert!(!is_error, "{content}");
    assert_eq!(content, "```json\n{\n  \"total\": 2\n}\n```");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_image_becomes_a_file_of_the_thread_and_the_model_gets_its_path() {
    use base64::Engine;
    let png = b"\x89PNG imagem de teste";
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let fake = FakeServer::new().tool_returning(
        "foto",
        json!({"content": [
            {"type": "text", "text": "legenda"},
            {"type": "image", "data": data, "mimeType": "image/png"},
        ]}),
    );

    let (content, is_error, env) = invoked(&fake, "fake__foto", json!({})).await;

    assert!(!is_error, "{content}");
    let files: Vec<_> = std::fs::read_dir(env.instance().join("files"))
        .unwrap()
        .flat_map(|thread| std::fs::read_dir(thread.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let path = &files[0];
    assert_eq!(std::fs::read(path).unwrap(), png);
    assert_eq!(path.extension().unwrap(), "png");
    assert_eq!(
        content,
        format!(
            "```\nlegenda\n```\n\n![MCP image]({path})\n[The MCP server returned an image \
             (image/png, {} bytes). It was saved as a file of this thread at `{path}`; you \
             cannot see it, but you can pass the path to a tool or show it to the person.]",
            png.len(),
            path = path.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_text_is_retained_in_pages_of_read_tool_output() {
    let long = "linha de um resultado longo\n".repeat(2000);
    let fake = FakeServer::new().tool_returning(
        "longo",
        json!({"content": [{"type": "text", "text": long}]}),
    );

    let (content, is_error, _env) = invoked(&fake, "fake__longo", json!({})).await;

    assert!(!is_error);
    assert!(
        content.starts_with("```\nlinha de um resultado longo\n"),
        "{content}"
    );
    assert!(
        content.ends_with("pages; this is page 1. Read the others with read_tool_output.]"),
        "{content}"
    );
    assert!(content.len() < long.len());
}

/// A seção dos servidores MCP no `system` do request de número `index`.
fn mcp_section(server: &TestServer, index: usize) -> String {
    let system = common::system_text(&server.requests()[index].json()).unwrap();
    let start = system
        .find("## MCP servers\n")
        .expect("o system não tem a seção do MCP");
    let end = system.find("\n\n## Environment\n").unwrap();
    system[start..end].to_owned()
}

/// O `system` do request de número `index`, como foi no corpo.
fn raw_system(server: &TestServer, index: usize) -> String {
    server.requests()[index].json()["system"].to_string()
}

/// A seção dos servidores MCP com estes nomes configurados, que não diz o estado de nenhum.
fn configured(names: &[&str]) -> String {
    let lines: Vec<String> = names.iter().map(|name| format!("- `{name}`")).collect();
    format!(
        "## MCP servers\n\nThese MCP servers are configured for this thread:\n{}\n\nFind a \
         server's tools with `search_mcp_tools`, then call one with `invoke_mcp_tool`. Both say \
         when a server is still connecting or unavailable.",
        lines.join("\n")
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_connects_without_holding_the_first_request_and_the_search_waits_for_it() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    server.reply(done());
    let fake = FakeServer::new()
        .tool("echo", "Echoes the text.", echo_schema())
        .gated();
    let env = declared(&server, &fake, json!({})).await;

    let mut handle = env.start("Busque").await;
    loop {
        match common::next(&mut handle).await {
            Some(trama_runtime::TurnEvent::ToolStarted { name, .. })
                if name == "search_mcp_tools" =>
            {
                break;
            }
            Some(_) => {}
            None => panic!("o turno terminou sem buscar"),
        }
    }
    assert_eq!(server.requests().len(), 1);
    fake.open_gate();
    let thread = handle.thread();
    finish(handle).await;
    let second = env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let (content, _) = result(&server, 1);
    assert!(content.contains("### `fake__echo`"), "{content}");
    assert_eq!(mcp_section(&server, 0), configured(&["fake"]));
    // A primeira rodada sai antes do `initialize`, a segunda depois, e o turno seguinte com o
    // servidor pronto: o prefixo é o mesmo nas três.
    assert_eq!(raw_system(&server, 0), raw_system(&server, 1));
    assert_eq!(raw_system(&server, 0), raw_system(&server, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_fails_to_connect_is_reported_and_the_prompt_stays_the_same() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": "echo"}));
    server.reply(done());
    let good = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    let bad = FakeServer::new().exiting_at_start(3);
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": bad.entry(), "bom": good.entry()}}}),
    );

    let handle = env.start("Busque").await;
    let thread = handle.thread();
    finish(handle).await;
    let second = env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let (content, is_error) = result(&server, 1);
    assert!(!is_error);
    assert!(content.contains("### `bom__echo`"), "{content}");
    assert!(
        content.contains("\n\nServer `fake` is unavailable: it failed to connect: "),
        "{content}"
    );
    assert!(content.contains("fake server exits at start"), "{content}");
    assert_eq!(mcp_section(&server, 0), configured(&["bom", "fake"]));
    assert_eq!(raw_system(&server, 0), raw_system(&server, 2));
}

/// A regra do M5: nenhuma seção do system prompt depende de timing ou de estado de runtime.
#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_ignores_the_clock_and_the_state_of_the_servers() {
    let server = TestServer::start().await;
    server.reply(done());
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    server.reply(done());
    let fake = FakeServer::new()
        .tool("echo", "Echoes the text.", echo_schema())
        .gated();
    let env = declared(&server, &fake, json!({})).await;

    // O primeiro turno sai com o servidor conectando; a busca do segundo espera ele ficar pronto,
    // e o terceiro sai com ele pronto, horas depois.
    let handle = env.start("Oi").await;
    let thread = handle.thread();
    finish(handle).await;
    fake.open_gate();
    for prompt in ["Busque", "De novo"] {
        env.clock.advance(3 * 60 * 60 * 1000);
        let next = env
            .runtime
            .prompt_thread(thread, trama_runtime::Prompt::text(prompt))
            .await
            .unwrap()
            .started()
            .unwrap();
        finish(next).await;
    }

    let (content, _) = result(&server, 2);
    assert!(content.contains("### `fake__echo`"), "{content}");
    assert_eq!(raw_system(&server, 0), raw_system(&server, 1));
    assert_eq!(raw_system(&server, 0), raw_system(&server, 3));
}

/// O modelo chama a tool `name` com `input`, sem terminar depois.
fn asks(server: &TestServer, name: &str, input: &Value) {
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_search_and_the_call_say_which_servers_still_connect_and_which_are_unavailable() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    asks(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "cai__morre", "arguments": {}}),
    );
    asks(&server, "search_mcp_tools", &json!({"query": ""}));
    asks(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "cai__echo", "arguments": {"text": "oi"}}),
    );
    calls(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "fora__echo", "arguments": {"text": "oi"}}),
    );
    let reconnecting = FakeServer::new()
        .tool_replying("morre", json!({"exit": 1}))
        .tool("echo", "Echoes the text.", echo_schema())
        .gated();
    reconnecting.open_gate();
    let down = FakeServer::new().exiting_at_start(3);
    let env = Env::new(&server).await;
    let servers = json!({"cai": reconnecting.entry(), "fora": down.entry()});
    instance_settings(&env.instance(), &json!({"mcp": {"servers": servers}}));

    let handle = env.start("Busque").await;
    let thread = handle.thread();
    finish(handle).await;
    // A reconexão do `cai` fica presa no portão, e cada tentativa desiste depois de 1 s: a busca
    // e a chamada esperam esse prazo e o acham ainda conectando.
    reconnecting.close_gate();
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": servers, "connect_timeout_ms": 1_000, "max_reconnects": 50}}),
    );
    let second = env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let (first, _) = result(&server, 1);
    assert!(first.contains("### `cai__echo`"), "{first}");
    let (lost, _) = result(&server, 3);
    assert!(
        lost.starts_with("MCP server cai closed the connection"),
        "{lost}"
    );
    let (search, is_error) = result(&server, 4);
    assert!(!is_error);
    assert!(
        search.starts_with(
            "No MCP tools are available.\n\nServer `cai` is still connecting: search again in a \
             moment to see its tools.\n\nServer `fora` is unavailable: it failed to connect: "
        ),
        "{search}"
    );
    assert_eq!(
        result(&server, 5),
        (
            "MCP server cai is still connecting; call the tool again in a moment.".to_owned(),
            true
        )
    );
    let (unavailable, is_error) = result(&server, 6);
    assert!(is_error);
    assert!(
        unavailable.starts_with("MCP server fora is not connected: it failed to connect: "),
        "{unavailable}"
    );
    assert!(
        unavailable.contains("fake server exits at start"),
        "{unavailable}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_runs_in_the_checkout_with_the_project_dir_and_dies_with_the_runtime() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    let env = declared(&server, &fake, json!({})).await;

    finish(env.start("Busque").await).await;

    let launches = fake.wait_launches(1);
    assert_eq!(launches.len(), 1);
    let launch = &launches[0];
    let root = std::fs::canonicalize(env.project()).unwrap();
    assert_eq!(
        std::fs::canonicalize(launch["cwd"].as_str().unwrap()).unwrap(),
        root
    );
    assert_eq!(
        launch["env"]["CLAUDE_PROJECT_DIR"],
        root.display().to_string()
    );
    assert_eq!(launch["env"]["HOME"], env.home().display().to_string());
    let pid = launch["pid"].as_u64().unwrap();
    assert!(common::mcp::alive(pid));
    drop(env);
    common::mcp::wait_death(pid);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_mcp_disabled_no_server_connects_and_the_model_has_no_mcp_tool() {
    let server = TestServer::start().await;
    server.reply(done());
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    let env = declared(&server, &fake, json!({"enabled": false})).await;

    finish(env.start("Oi").await).await;

    assert!(!offered(&server, 0).iter().any(|name| name.contains("mcp")));
    let system = common::system_text(&server.requests()[0].json()).unwrap();
    assert!(!system.contains("## MCP servers"), "{system}");
    assert_eq!(fake.launches(), Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_command_refuses_the_prompt_with_the_key() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": {"args": ["x"]}}}}),
    );
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(opened.opened.checkout.id, trama_runtime::Prompt::text("Oi"))
        .await
        .unwrap_err();

    let message = refused.to_string();
    assert!(message.contains("`mcp.servers.fake`"), "{message}");
    assert!(message.contains("`command`"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_connect_timeout_leaves_a_slow_server_unavailable() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let fake = FakeServer::new()
        .tool("echo", "Echoes the text.", echo_schema())
        .gated();
    let env = declared(&server, &fake, json!({"connect_timeout_ms": 300})).await;

    finish(env.start("Busque").await).await;

    let (content, _) = result(&server, 1);
    assert_eq!(
        content,
        "No MCP tools are available.\n\nServer `fake` is unavailable: it did not connect within \
         300 ms."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_request_timeout_bounds_the_listing_of_the_tools() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let fake = FakeServer::new()
        .tool("echo", "Echoes the text.", echo_schema())
        .slow_listing(5_000);
    let env = declared(&server, &fake, json!({"request_timeout_ms": 300})).await;

    finish(env.start("Busque").await).await;

    let (content, _) = result(&server, 1);
    assert_eq!(
        content,
        "No MCP tools are available.\n\nServer `fake` is unavailable: it did not list its tools \
         within 300 ms."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_without_response_nor_progress_times_out_and_progress_keeps_it_alive() {
    // O calado só acaba pelo prazo; o falante passa do dobro do prazo, com folga de sobra entre
    // um progresso e outro para a máquina carregada.
    let fake = FakeServer::new()
        .tool_replying("calado", json!({"sleep_ms": 600_000}))
        .tool_replying(
            "falante",
            json!({"sleep_ms": 4_000, "progress_every_ms": 100, "result": {
                "content": [{"type": "text", "text": "terminei"}],
            }}),
        );
    let server = TestServer::start().await;
    calls(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "fake__calado", "arguments": {}}),
    );
    calls(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "fake__falante", "arguments": {}}),
    );
    let env = declared(&server, &fake, json!({"stdio_idle_timeout_ms": 2_000})).await;

    let handle = env.start("Chame").await;
    let thread = handle.thread();
    finish(handle).await;
    let second = env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    assert_eq!(
        result(&server, 1),
        (
            "MCP tool fake__calado timed out: the server sent no response nor progress for \
             2 s."
                .to_owned(),
            true
        )
    );
    assert_eq!(result(&server, 3), ("```\nterminei\n```".to_owned(), false));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_dies_reconnects_for_the_next_call() {
    let fake = FakeServer::new()
        .tool_replying("morre", json!({"exit": 1}))
        .tool("echo", "Echoes the text.", echo_schema());
    let server = TestServer::start().await;
    calls(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "fake__morre", "arguments": {}}),
    );
    calls(
        &server,
        "invoke_mcp_tool",
        &json!({"tool_id": "fake__echo", "arguments": {"text": "voltei"}}),
    );
    let env = declared(&server, &fake, json!({})).await;

    let handle = env.start("Chame").await;
    let thread = handle.thread();
    finish(handle).await;
    let second = env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    assert_eq!(
        result(&server, 1),
        (
            "MCP server fake closed the connection during the call to fake__morre; it \
             reconnects for the next call."
                .to_owned(),
            true
        )
    );
    assert_eq!(
        result(&server, 3),
        ("```\n{\"text\":\"voltei\"}\n```".to_owned(), false)
    );
    assert_eq!(fake.launches().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_search_can_look_at_one_server_and_shows_it_to_who_follows_the_turn() {
    let server = TestServer::start().await;
    calls(
        &server,
        "search_mcp_tools",
        &json!({"query": "echo", "server": "fake"}),
    );
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    let env = declared(&server, &fake, json!({"connect_timeout_ms": 0})).await;

    let (events, _) = finish(env.start("Busque").await).await;

    let summaries: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            trama_runtime::TurnEvent::ToolStarted { summary, .. } => Some(summary.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(summaries, ["echo in fake"]);
    let (content, is_error) = result(&server, 1);
    assert!(!is_error, "{content}");
    assert!(content.contains("### `fake__echo`"), "{content}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_input_outside_the_schema_of_the_mcp_tools_is_refused() {
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo_schema());
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": 3}));
    calls(&server, "invoke_mcp_tool", &json!({"arguments": {}}));
    let env = declared(&server, &fake, json!({})).await;

    let handle = env.start("Busque").await;
    let thread = handle.thread();
    finish(handle).await;
    let second = env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("Chame"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let (search, search_failed) = result(&server, 1);
    let (invoke, invoke_failed) = result(&server, 3);
    assert!(search_failed && invoke_failed);
    assert!(search.starts_with("Invalid input: "), "{search}");
    assert!(
        invoke.starts_with("Invalid input: missing field `tool_id`"),
        "{invoke}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_name_without_letter_nor_number_refuses_the_prompt_with_the_key() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let fake = FakeServer::new();
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"__": fake.entry()}}}),
    );
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(opened.opened.checkout.id, trama_runtime::Prompt::text("Oi"))
        .await
        .unwrap_err();

    let message = refused.to_string();
    assert!(message.contains("`mcp.servers.__`"), "{message}");
    assert!(message.contains("letra ou um número ASCII"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_over_http_is_called_with_the_declared_headers() {
    let fake = HttpFakeServer::start(&json!({
        "tools": [{"name": "echo", "description": "Echoes."}],
        "require_headers": {"authorization": "Bearer segredo"},
    }));
    let server = TestServer::start().await;
    let input = json!({"tool_id": "remoto__echo", "arguments": {"texto": "oi"}});
    calls(&server, "invoke_mcp_tool", &input);
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"remoto": {
            "type": "http",
            "url": fake.url,
            "headers": {"Authorization": "Bearer segredo", "X-Time": "trama"},
        }}}}),
    );

    finish(env.start("Chame").await).await;

    let (content, is_error) = result(&server, 1);
    assert!(!is_error, "{content}");
    assert_eq!(content, "```\n{\"texto\":\"oi\"}\n```");
    assert!(
        fake.requests()
            .iter()
            .all(|request| request["headers"]["x-time"] == "trama"),
        "{:?}",
        fake.requests()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_over_sse_or_websocket_is_left_out_with_a_warning() {
    let server = TestServer::start().await;
    server.reply(done());
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {
            "antigo": {"type": "sse", "url": "http://127.0.0.1:9/sse"},
            "socket": {"type": "ws", "url": "ws://127.0.0.1:9/ws"},
        }}}),
    );

    let (events, _) = finish(env.start("Oi").await).await;

    let file = env.instance().join("settings.json");
    let warned: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::McpServersLeftOut { problems } => Some(problems.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        warned,
        [
            format!(
                "o servidor MCP `antigo` em {} fica de fora: o transporte SSE, que o MCP deixou \
                 de usar, não é falado pelo Trama; use `http`",
                file.display()
            ),
            format!(
                "o servidor MCP `socket` em {} fica de fora: o transporte WebSocket não é falado \
                 pelo Trama",
                file.display()
            ),
        ]
    );
    assert!(
        !offered(&server, 0).iter().any(|name| name.contains("mcp")),
        "{:?}",
        offered(&server, 0)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_of_the_workspace_replaces_the_whole_entry_of_the_instance_with_its_name() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let env = Env::new(&server).await;
    let fake = FakeServer::new().tool("echo", "Echoes.", json!({"type": "object"}));
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": {
            "type": "http",
            "url": "http://127.0.0.1:9/mcp",
            "env": {"DA_INSTANCIA": "sim"},
        }}}}),
    );
    let workspace = env.project().join(".trama");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(
        workspace.join("settings.json"),
        json!({"mcp": {"servers": {"fake": fake.entry()}}}).to_string(),
    )
    .unwrap();

    finish(env.start("Busque").await).await;

    let (content, is_error) = result(&server, 1);
    assert!(!is_error, "{content}");
    assert!(content.contains("### `fake__echo`"), "{content}");
    let launched = &fake.launches()[0];
    assert!(launched["env"].get("DA_INSTANCIA").is_none(), "{launched}");
}
