//! Os prompts MCP pela API do runtime (I36 do grill do M4b): cada prompt de um servidor é uma
//! skill `servidor:prompt` que a pessoa invoca com `/servidor:prompt args`, com os argumentos nos
//! campos do prompt e as mensagens dele no prompt da pessoa. O `UserPromptExpansion` dispara antes,
//! e os prompts não entram na listagem do modelo. O servidor é o falso do `trama-mcp`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use trama_core::{ThreadId, TurnState};
use trama_runtime::{Prompt, RuntimeError};

/// O servidor falso com o prompt `revisar`, de um argumento obrigatório e um opcional, que devolve
/// uma mensagem da pessoa e uma do assistente.
fn reviewing() -> FakeServer {
    FakeServer::new().prompt(json!({
        "name": "revisar",
        "description": "Revisa um PR.",
        "arguments": [{"name": "pr", "required": true}, {"name": "foco"}],
        "messages": [
            {"role": "user", "content": {"type": "text", "text": "Revise o PR {pr} com foco em {foco}."}},
            {"role": "assistant", "content": {"type": "text", "text": "Começo pelos testes."}},
        ],
    }))
}

/// Um projeto aberto como workspace, com servidores MCP falsos declarados nas settings da
/// instância.
struct Scene {
    server: TestServer,
    env: Env,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        env.runtime.open_workspace(env.project()).await.unwrap();
        Self { server, env }
    }

    /// Grava as settings da instância com estes servidores, pelo nome, e estes hooks.
    fn settings(&self, servers: &[(&str, &FakeServer)], hooks: &Value) {
        let servers: serde_json::Map<String, Value> = servers
            .iter()
            .map(|(name, fake)| ((*name).to_owned(), fake.entry()))
            .collect();
        instance_settings(
            &self.env.instance(),
            &json!({"mcp": {"servers": servers}, "hooks": hooks}),
        );
    }

    /// Roda um turno numa thread nova com o prompt e devolve a thread.
    async fn turn(&self, prompt: &str) -> ThreadId {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let handle = self.env.start(prompt).await;
        let thread = handle.thread();
        let (_, outcome) = finish(handle).await;
        assert!(
            matches!(outcome.turn.state, TurnState::Completed { .. }),
            "{outcome:?}"
        );
        thread
    }

    /// O erro do prompt que o runtime recusou antes de abrir a thread.
    async fn refused(&self, prompt: &str) -> RuntimeError {
        let opened = self
            .env
            .runtime
            .open_workspace(self.env.project())
            .await
            .unwrap();
        match self
            .env
            .runtime
            .start_thread(opened.opened.checkout.id, Prompt::text(prompt))
            .await
        {
            Ok(_) => panic!("o prompt {prompt:?} foi enviado"),
            Err(error) => error,
        }
    }

    /// O request `index` ao modelo.
    fn request(&self, index: usize) -> Value {
        self.server.requests()[index].json()
    }

    /// Os textos da primeira mensagem do request `index`, o prompt como o modelo o recebeu.
    fn prompt(&self, index: usize) -> Vec<String> {
        self.request(index)["messages"][0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|block| block["text"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// O bloco que o modelo recebe com o prompt MCP que a pessoa invocou.
fn invoked(name: &str, messages: &str) -> String {
    format!(
        "The person invoked the MCP prompt `{name}` with `/{name}`. Its messages are below, with \
         the arguments already in place; follow them directly.\n\n<mcp_prompt \
         name=\"{name}\">\n{messages}\n</mcp_prompt>"
    )
}

/// Um script executável em `dir`, com o corpo em bash, e o hook `command` que o roda.
fn script(dir: &Path, name: &str, body: &str) -> Value {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    json!({ "type": "command", "command": format!("'{}'", path.display()) })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_the_person_invokes_brings_its_messages_with_the_arguments_in_its_fields() {
    let scene = Scene::new().await;
    let fake = reviewing();
    scene.settings(&[("fake", &fake)], &json!({}));

    scene.turn("/fake:revisar 42 \"testes de unidade\"").await;

    assert_eq!(
        scene.prompt(0),
        [
            "/fake:revisar 42 \"testes de unidade\"".to_owned(),
            invoked(
                "fake:revisar",
                "Revise o PR 42 com foco em testes de unidade.\n\n[assistant]\nComeço pelos \
                 testes."
            ),
        ]
    );
    assert_eq!(
        fake.prompts(),
        [json!({"name": "revisar", "arguments": {"pr": "42", "foco": "testes de unidade"}})]
    );
    let system = scene.request(0)["system"].to_string();
    assert!(!system.contains("revisar"), "{system}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_of_the_command_is_the_longest_known_name_before_the_prompt() {
    let scene = Scene::new().await;
    let fake = FakeServer::new().prompt(json!({
        "name": "revisar:rapido",
        "description": "Revisa depressa.",
        "messages": [{"role": "user", "content": {"type": "text", "text": "Revise depressa."}}],
    }));
    scene.settings(&[("fake", &fake)], &json!({}));

    scene.turn("/fake:revisar:rapido").await;

    assert_eq!(
        scene.prompt(0),
        [
            "/fake:revisar:rapido".to_owned(),
            invoked("fake:revisar:rapido", "Revise depressa."),
        ]
    );
    assert_eq!(
        fake.prompts(),
        [json!({"name": "revisar:rapido", "arguments": {}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_words_past_the_last_argument_go_with_it_and_a_missing_required_one_refuses() {
    let scene = Scene::new().await;
    let fake = reviewing();
    scene.settings(&[("fake", &fake)], &json!({}));

    scene.turn("/fake:revisar 7 só a doc").await;
    let missing = scene.refused("/fake:revisar").await;

    assert_eq!(
        fake.prompts(),
        [json!({"name": "revisar", "arguments": {"pr": "7", "foco": "só a doc"}})]
    );
    assert!(missing.is_usage(), "{missing:?}");
    assert_eq!(
        missing.to_string(),
        "o `/fake:revisar` não expandiu o prompt MCP, e o prompt não foi enviado: falta o \
         argumento obrigatório `pr`; use `/fake:revisar <pr> [foco]`"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_no_prompt_goes_as_typed_and_a_server_that_is_down_refuses_the_prompt() {
    let scene = Scene::new().await;
    let fake = reviewing();
    let down = FakeServer::new().exiting_at_start(3);
    scene.settings(&[("fake", &fake), ("fora", &down)], &json!({}));

    scene.turn("/fake:nada 1").await;
    scene.turn("/outro:revisar 1").await;
    let unavailable = scene.refused("/fora:revisar 1").await;

    assert_eq!(scene.prompt(0), ["/fake:nada 1"]);
    assert_eq!(scene.prompt(1), ["/outro:revisar 1"]);
    assert_eq!(fake.prompts(), Vec::<Value>::new());
    let RuntimeError::McpPromptRefused { command, reason } = &unavailable else {
        panic!("{unavailable:?}");
    };
    assert_eq!(command, "fora:revisar");
    assert!(
        reason.starts_with("o servidor MCP `fora` não está conectado: "),
        "{reason}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_expansion_hook_sees_the_mcp_prompt_adds_context_and_can_refuse_it() {
    let scene = Scene::new().await;
    let fake = reviewing().prompt(json!({"name": "proibido"}));
    let scratch = tempfile::tempdir().unwrap();
    let stdin = scratch.path().join("stdin.json");
    let context = script(
        scratch.path(),
        "contexto.sh",
        &format!("cat > '{}'\necho 'Siga o checklist.'", stdin.display()),
    );
    let refusing = script(scratch.path(), "recusa.sh", "echo 'não' >&2\nexit 2");
    scene.settings(
        &[("fake", &fake)],
        &json!({"UserPromptExpansion": [
            {"matcher": "fake:revisar", "hooks": [context]},
            {"matcher": "fake:proibido", "hooks": [refusing]},
        ]}),
    );

    let thread = scene.turn("/fake:revisar 42").await;
    let refused = scene.refused("/fake:proibido").await;

    assert_eq!(
        scene.prompt(0)[2],
        "<system-reminder>\nUserPromptExpansion hook additional context: Siga o \
         checklist.\n</system-reminder>"
    );
    let received: Value = serde_json::from_str(&fs::read_to_string(&stdin).unwrap()).unwrap();
    assert_eq!(
        received,
        json!({
            "session_id": thread.to_string(),
            "transcript_path": scene
                .env
                .instance()
                .join("transcripts")
                .join(format!("{thread}.jsonl"))
                .display()
                .to_string(),
            "cwd": fs::canonicalize(scene.env.project()).unwrap().display().to_string(),
            "hook_event_name": "UserPromptExpansion",
            "expansion_type": "mcp_prompt",
            "command_name": "fake:revisar",
            "command_args": "42",
            "command_source": "mcp",
            "prompt": "/fake:revisar 42",
        })
    );
    assert!(
        matches!(&refused, RuntimeError::ExpansionRefused { command, reason }
            if command == "fake:proibido" && reason == "não"),
        "{refused:?}"
    );
    assert_eq!(
        fake.prompts(),
        [json!({"name": "revisar", "arguments": {"pr": "42"}})]
    );
}
