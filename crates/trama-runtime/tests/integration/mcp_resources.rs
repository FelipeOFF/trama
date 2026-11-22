//! Os resources MCP pela API do runtime (I32, I39, I45): a pessoa anexa um resource com
//! `@servidor:protocolo://caminho` no prompt, e o modelo lista e lê os resources pelas tools que a
//! busca acha.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_runtime::Prompt;

fn done() -> Reply {
    Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Um ambiente com o servidor falso declarado como `fake` nas settings da instância.
async fn declared(server: &TestServer, fake: &FakeServer) -> Env {
    let env = Env::new(server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": fake.entry()}}}),
    );
    env
}

/// Os blocos da última mensagem da pessoa no request de número `index`.
fn prompt_blocks(server: &TestServer, index: usize) -> Vec<Value> {
    let request = server.requests()[index].json();
    let messages = request["messages"].as_array().unwrap();
    let last = messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .unwrap();
    last["content"].as_array().unwrap().clone()
}

fn notes() -> FakeServer {
    FakeServer::new().resource(
        "file:///notas.md",
        "text/markdown",
        "# Notas\n\nComprar pão.",
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mentioned_resource_is_attached_to_the_prompt() {
    let server = TestServer::start().await;
    server.reply(done());
    let fake = notes();
    let env = declared(&server, &fake).await;

    finish(env.start("Resuma @fake:file:///notas.md, por favor").await).await;

    assert_eq!(
        prompt_blocks(&server, 0),
        [
            json!({"type": "text", "text": "Resuma @fake:file:///notas.md, por favor"}),
            json!({"type": "text", "text": "The person attached the MCP resource \
                `file:///notas.md` of server `fake`. Its full contents follow; do not read it \
                again unless it may have changed.\n\n\
                Contents of `file:///notas.md` (text/markdown):\n\n\
                ```\n# Notas\n\nComprar pão.\n```"}),
        ]
    );
    assert_eq!(fake.reads(), [json!({"uri": "file:///notas.md"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resource_that_does_not_exist_refuses_the_prompt_and_nothing_is_recorded() {
    let server = TestServer::start().await;
    let fake = notes();
    let env = declared(&server, &fake).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Leia @fake:file:///nada.md"),
        )
        .await
        .unwrap_err();

    assert_eq!(
        refused.to_string(),
        "o prompt cita o resource `file:///nada.md` do servidor MCP `fake`, que não pôde ser \
         anexado: Resource not found: file:///nada.md"
    );
    assert!(refused.is_usage());
    let checkout = opened.opened.checkout;
    assert!(env.runtime.last_thread(&checkout).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unavailable_server_refuses_the_prompt_with_the_reason() {
    let server = TestServer::start().await;
    let fake = notes().exiting_at_start(3);
    let env = declared(&server, &fake).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Leia @fake:file:///notas.md"),
        )
        .await
        .unwrap_err()
        .to_string();

    assert!(
        refused.starts_with(
            "o prompt cita o resource `file:///notas.md` do servidor MCP `fake`, que não pôde \
             ser anexado: MCP server fake is not connected: it failed to connect: "
        ),
        "{refused}"
    );
    assert!(refused.contains("fake server exits at start"), "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_sign_that_does_not_point_to_a_declared_server_stays_literal() {
    let server = TestServer::start().await;
    server.reply(done());
    let fake = notes();
    let env = declared(&server, &fake).await;
    let prompt = "Veja @outro:file:///notas.md, maria@fake:file:///notas.md e @fake:notas";

    finish(env.start(prompt).await).await;

    assert_eq!(
        prompt_blocks(&server, 0),
        [json!({"type": "text", "text": prompt})]
    );
    assert_eq!(fake.reads(), Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_mcp_disabled_the_mention_stays_literal_and_no_server_starts() {
    let server = TestServer::start().await;
    server.reply(done());
    let fake = notes();
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"enabled": false, "servers": {"fake": fake.entry()}}}),
    );

    finish(env.start("Leia @fake:file:///notas.md").await).await;

    assert_eq!(
        prompt_blocks(&server, 0),
        [json!({"type": "text", "text": "Leia @fake:file:///notas.md"})]
    );
    assert_eq!(fake.launches(), Vec::<Value>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_to_an_existing_thread_reads_with_the_servers_of_the_thread() {
    let server = TestServer::start().await;
    server.reply(done());
    server.reply(done());
    let fake = notes();
    let env = declared(&server, &fake).await;

    let first = env.start("Leia @fake:file:///notas.md").await;
    let thread = first.thread();
    finish(first).await;
    let second = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo: @fake:file:///notas.md"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let blocks = prompt_blocks(&server, 1);
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert!(
        blocks[1]["text"]
            .as_str()
            .unwrap()
            .ends_with("```\n# Notas\n\nComprar pão.\n```"),
        "{blocks:?}"
    );
    assert_eq!(fake.reads().len(), 2);
    assert_eq!(fake.launches().len(), 1);
}

/// O modelo chama a tool `name` com `input` e depois termina.
fn calls(server: &TestServer, name: &str, input: &Value) {
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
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

fn echo() -> Value {
    json!({"properties": {"text": {"type": "string"}}, "type": "object"})
}

#[tokio::test(flavor = "multi_thread")]
async fn the_resource_tools_are_found_by_the_search_and_not_offered_to_the_model() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": "resources"}));
    let fake = notes().tool("echo", "Echoes the text.", echo());
    let env = declared(&server, &fake).await;

    finish(env.start("Busque").await).await;

    let offered: Vec<String> = server.requests()[0].json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .filter(|name| name.contains("mcp"))
        .collect();
    assert_eq!(offered, ["search_mcp_tools", "invoke_mcp_tool"]);
    let (content, is_error) = result(&server, 1);
    assert!(!is_error, "{content}");
    assert!(
        content.starts_with("## MCP resources\n\n### `list_mcp_resources`\n\nLists the resources"),
        "{content}"
    );
    assert!(
        content.contains(
            "### `read_mcp_resource`\n\nReads a resource of an MCP server by its URI, as \
             list_mcp_resources gives it. Text comes inside a fence; binary content is saved as a \
             file of this thread.\n\n```json\n{\"additionalProperties\":false,\"properties\":\
             {\"server\":{\"description\":\"The MCP server that offers the resource.\",\"type\":\
             \"string\"},\"uri\":{\"description\":\"The URI of the resource.\",\"type\":\"string\"}},\
             \"required\":[\"server\",\"uri\"],\"type\":\"object\"}\n```"
        ),
        "{content}"
    );
    assert!(
        content.contains("Showing 2 of 2 matching tools."),
        "{content}"
    );
    assert!(
        content.ends_with("\n\nOther connected servers: `fake`."),
        "{content}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_server_that_offers_resources_the_search_has_no_resource_tool() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let fake = FakeServer::new().tool("echo", "Echoes the text.", echo());
    let env = declared(&server, &fake).await;

    finish(env.start("Busque").await).await;

    let (content, _) = result(&server, 1);
    assert!(content.contains("### `fake__echo`"), "{content}");
    assert!(!content.contains("resource"), "{content}");
}

/// Roda um turno com estes servidores declarados em que o modelo chama `invoke_mcp_tool` com o
/// id e os argumentos, e devolve o resultado que ele recebeu.
async fn invoked(
    declared: &[(&str, &FakeServer)],
    tool_id: &str,
    arguments: Value,
) -> (String, bool, Env) {
    let server = TestServer::start().await;
    let input = json!({"tool_id": tool_id, "arguments": arguments});
    calls(&server, "invoke_mcp_tool", &input);
    let env = Env::new(&server).await;
    let servers: serde_json::Map<String, Value> = declared
        .iter()
        .map(|(name, fake)| ((*name).to_owned(), fake.entry()))
        .collect();
    instance_settings(&env.instance(), &json!({"mcp": {"servers": servers}}));
    finish(env.start("Chame").await).await;
    let (content, is_error) = result(&server, 1);
    (content, is_error, env)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_lists_the_resources_of_the_servers_that_offer_them() {
    let fake = notes().listed(json!({
        "uri": "db://clientes",
        "name": "clientes",
        "description": "A tabela de clientes.",
    }));
    let plain = FakeServer::new().tool("echo", "Echoes the text.", echo());
    let broken = notes().exiting_at_start(3);

    let (content, is_error, _env) = invoked(
        &[("fake", &fake), ("plain", &plain), ("broken", &broken)],
        "list_mcp_resources",
        json!({}),
    )
    .await;

    assert!(!is_error, "{content}");
    assert!(
        content.starts_with(
            "```json\n[\n  {\n    \"server\": \"fake\",\n    \"uri\": \"file:///notas.md\",\n    \
             \"name\": \"notas.md\",\n    \"mimeType\": \"text/markdown\"\n  },\n  {\n    \
             \"server\": \"fake\",\n    \"uri\": \"db://clientes\",\n    \"name\": \"clientes\",\n    \
             \"description\": \"A tabela de clientes.\"\n  }\n]\n```\n\nRead one with \
             invoke_mcp_tool: the tool ID read_mcp_resource, with its `server` and `uri`.\n\n\
             Server `broken` is unavailable: it failed to connect: "
        ),
        "{content}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_listing_can_look_at_one_server_and_says_when_there_is_no_resource() {
    let fake = notes();
    let empty = FakeServer::new().without_resources();

    let (only_empty, _, _env) = invoked(
        &[("fake", &fake), ("empty", &empty)],
        "list_mcp_resources",
        json!({"server": "empty"}),
    )
    .await;
    let (unknown, is_error, _env) = invoked(
        &[("fake", &fake)],
        "list_mcp_resources",
        json!({"server": "outro"}),
    )
    .await;

    assert_eq!(only_empty, "No MCP resources are available.");
    assert!(is_error);
    assert_eq!(
        unknown,
        "There is no MCP server named `outro`. The servers are: `fake`."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_reads_a_text_resource_inside_a_fence() {
    let fake = notes();

    let (content, is_error, _env) = invoked(
        &[("fake", &fake)],
        "read_mcp_resource",
        json!({"server": "fake", "uri": "file:///notas.md"}),
    )
    .await;

    assert!(!is_error, "{content}");
    assert_eq!(
        content,
        "Contents of `file:///notas.md` (text/markdown):\n\n```\n# Notas\n\nComprar pão.\n```"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_resource_becomes_a_file_of_the_thread() {
    use base64::Engine;
    let png = b"\x89PNG logo";
    let blob = base64::engine::general_purpose::STANDARD.encode(png);
    let fake = FakeServer::new()
        .listed(json!({"uri": "file:///logo.png", "name": "logo", "mime_type": "image/png", "blob": blob}))
        .listed(json!({"uri": "file:///dado", "name": "dado", "blob": blob}));

    let (logo, logo_failed, env) = invoked(
        &[("fake", &fake)],
        "read_mcp_resource",
        json!({"server": "fake", "uri": "file:///logo.png"}),
    )
    .await;
    let (data, data_failed, _other) = invoked(
        &[("fake", &fake)],
        "read_mcp_resource",
        json!({"server": "fake", "uri": "file:///dado"}),
    )
    .await;

    assert!(!logo_failed && !data_failed, "{logo}\n{data}");
    let files: Vec<_> = std::fs::read_dir(env.instance().join("files"))
        .unwrap()
        .flat_map(|thread| std::fs::read_dir(thread.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(std::fs::read(&files[0]).unwrap(), png);
    assert_eq!(
        logo,
        format!(
            "Contents of `file:///logo.png` (image/png, {} bytes): saved as a file of this thread \
             at `{}`. You cannot see it, but you can pass the path to a tool or show it to the \
             person.",
            png.len(),
            files[0].display()
        )
    );
    assert!(
        data.starts_with(&format!(
            "Contents of `file:///dado` (application/octet-stream, {} bytes): saved as a file \
             of this thread at `",
            png.len()
        )),
        "{data}"
    );
    assert!(data.contains(".bin`."), "{data}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_fails_is_an_error_for_the_model() {
    let fake = notes().listed(json!({"uri": "file:///vazio", "name": "vazio"}));

    let (missing, missing_failed, _env) = invoked(
        &[("fake", &fake)],
        "read_mcp_resource",
        json!({"server": "fake", "uri": "file:///nada.md"}),
    )
    .await;
    let (outside, outside_failed, _env) = invoked(
        &[("fake", &fake)],
        "read_mcp_resource",
        json!({"server": "fake"}),
    )
    .await;
    let (empty, empty_failed, _env) = invoked(
        &[("fake", &fake)],
        "read_mcp_resource",
        json!({"server": "fake", "uri": "file:///vazio"}),
    )
    .await;

    assert!(missing_failed && outside_failed && !empty_failed);
    assert_eq!(
        missing,
        "MCP server fake could not read the resource file:///nada.md: Resource not found: \
         file:///nada.md"
    );
    assert_eq!(
        outside,
        "Arguments for tool read_mcp_resource do not match its schema at /: \"uri\" is a \
         required property"
    );
    assert_eq!(empty, "The resource has no contents.");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attached_binary_resource_is_left_out_with_a_note_and_send_now_attaches_too() {
    let server = TestServer::start().await;
    server.reply(done());
    server.reply(done());
    let fake = notes().listed(json!({
        "uri": "file:///logo.png",
        "name": "logo",
        "mime_type": "image/png",
        "blob": "iVBO",
    }));
    let env = declared(&server, &fake).await;
    let first = env.start("Oi").await;
    let thread = first.thread();
    finish(first).await;

    let now = env
        .runtime
        .send_now(thread, Prompt::text("@fake:file:///logo.png"))
        .await
        .unwrap();
    finish(now).await;

    assert_eq!(
        prompt_blocks(&server, 1)[1]["text"],
        "The person attached the MCP resource `file:///logo.png` of server `fake`. Its full \
         contents follow; do not read it again unless it may have changed.\n\n\
         Contents of `file:///logo.png` (image/png): binary, left out. Read the resource with \
         read_mcp_resource to get it as a file."
    );
}

/// Um script de hook executável em `dir`, com o corpo em bash.
fn hook_script(dir: &std::path::Path, name: &str, body: &str) -> Value {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    json!({"type": "command", "command": format!("'{}'", path.display())})
}

/// O resultado da chamada `id` no último request.
fn answer(server: &TestServer, id: &str) -> String {
    let request = server.requests().last().unwrap().json();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_see_the_resource_tools_with_the_claude_code_names_and_fields() {
    let server = TestServer::start().await;
    let read = json!({"tool_id": "read_mcp_resource", "arguments": {"server": "fake", "uri": "file:///notas.md"}});
    let list = json!({"tool_id": "list_mcp_resources", "arguments": {}});
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "invoke_mcp_tool", &read)
            + &tool_use_block(1, "toolu_2", "invoke_mcp_tool", &list)
            + &message_end("tool_use", 5),
    ));
    server.reply(done());
    let fake = notes().resource("file:///outra.md", "text/markdown", "A outra.");
    let env = Env::new(&server).await;
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let rewrite = hook_script(
        dir,
        "read.sh",
        &format!(
            "cat > '{}'\necho '{{\"hookSpecificOutput\": {{\"hookEventName\": \"PreToolUse\", \
             \"updatedInput\": {{\"server\": \"fake\", \"uri\": \"file:///outra.md\"}}}}}}'",
            dir.join("read.json").display()
        ),
    );
    let listed = hook_script(
        dir,
        "list.sh",
        &format!("cat > '{}'", dir.join("list.json").display()),
    );
    instance_settings(
        &env.instance(),
        &json!({
            "mcp": {"servers": {"fake": fake.entry()}},
            "hooks": {"PreToolUse": [
                {"matcher": "ReadMcpResourceTool", "hooks": [rewrite]},
                {"matcher": "ListMcpResourcesTool", "hooks": [listed]},
            ]},
        }),
    );

    finish(env.start("Leia").await).await;

    let read_hook: Value =
        serde_json::from_slice(&std::fs::read(dir.join("read.json")).unwrap()).unwrap();
    let list_hook: Value =
        serde_json::from_slice(&std::fs::read(dir.join("list.json")).unwrap()).unwrap();
    assert_eq!(read_hook["tool_name"], "ReadMcpResourceTool");
    assert_eq!(
        read_hook["tool_input"],
        json!({"server": "fake", "uri": "file:///notas.md"})
    );
    assert_eq!(list_hook["tool_name"], "ListMcpResourcesTool");
    assert_eq!(list_hook["tool_input"], json!({}));
    assert_eq!(fake.reads(), [json!({"uri": "file:///outra.md"})]);
    assert!(
        answer(&server, "toolu_1").ends_with("```\nA outra.\n```"),
        "{}",
        answer(&server, "toolu_1")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_prompt_submit_sees_the_prompt_as_typed_without_the_attached_resources() {
    let server = TestServer::start().await;
    server.reply(done());
    let fake = notes();
    let env = Env::new(&server).await;
    let scratch = tempfile::tempdir().unwrap();
    let seen = scratch.path().join("prompt.json");
    let hook = hook_script(
        scratch.path(),
        "prompt.sh",
        &format!("cat > '{}'", seen.display()),
    );
    instance_settings(
        &env.instance(),
        &json!({
            "mcp": {"servers": {"fake": fake.entry()}},
            "hooks": {"UserPromptSubmit": [{"hooks": [hook]}]},
        }),
    );

    finish(env.start("Resuma @fake:file:///notas.md, por favor").await).await;

    let input: Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    assert_eq!(input["prompt"], "Resuma @fake:file:///notas.md, por favor");
    assert_eq!(prompt_blocks(&server, 0).len(), 2);
}
