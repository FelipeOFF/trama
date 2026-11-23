//! A redaction dos pedidos de um agente ACP pela API do runtime (J52): o título, a descrição, o
//! comando, as opções e os campos de um pedido de permissão ou de elicitation chegam redigidos ao
//! consumidor e ao banco, com o mesmo conjunto dos outros pontos, e a resposta da pessoa vai ao
//! agente como ela a deu.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::fs;

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, TestServer, finish, next};
use serde_json::{Map, Value, json};
use trama_core::ThreadId;
use trama_core::external::{ExternalContent, ExternalEvent, Patch};
use trama_runtime::secrets::SecretName;
use trama_runtime::{
    ElicitationAnswer, ElicitationMode, ElicitationPrompt, ModelSpec, PermissionAnswer,
    PermissionPrompt, PermissionSubject, Prompt, TurnEvent, TurnHandle,
};

const VAULT: &str = "valor-do-cofre-0123456789";
const VAULT_MARKER: &str = "[redacted:API_TOKEN]";
const DOTENV: &str = "valor-do-env-9876543210";
const DOTENV_MARKER: &str = "[redacted:DB_PASSWORD]";
const TOKEN_MARKER: &str = "[redacted:github-token]";

/// Um token do GitHub sintético, montado por partes.
fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

/// Os três segredos num texto: o do cofre, o token de padrão e o do `.env`.
fn secrets() -> String {
    format!("{VAULT} {} {DOTENV}", github())
}

/// Os três marcadores, na ordem de [`secrets`].
fn markers() -> String {
    format!("{VAULT_MARKER} {TOKEN_MARKER} {DOTENV_MARKER}")
}

/// Guarda o valor no cofre e o outro no `.env` do projeto, antes do turno.
async fn keep(env: &Env, dotenv: &str) {
    env.runtime
        .secrets()
        .set(&"API_TOKEN".parse::<SecretName>().unwrap(), VAULT)
        .await
        .unwrap();
    fs::write(env.project().join(".env"), dotenv).unwrap();
}

fn leaks(text: &str) -> bool {
    [VAULT, github().as_str(), DOTENV]
        .iter()
        .any(|secret| text.contains(secret))
}

fn transcript(env: &Env, thread: ThreadId) -> String {
    format!(
        "{:?}",
        env.other_connection().load_transcript(thread).unwrap()
    )
}

async fn start(env: &Env) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap()
}

fn turn() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
}

/// Um pedido de permissão para rodar um comando, com o texto em cada campo, da sessão dada.
fn ask_command_as(script: Script, session: &str, id: Value, text: &str) -> Script {
    script.request(
        id,
        "session/request_permission",
        json!({
            "sessionId": session,
            "title": format!("Rodar {text}?"),
            "description": format!("O agente leu {text}"),
            "subject": {"type": "command", "command": format!("echo {text}"), "cwd": "/repo"},
            "options": [
                {"optionId": "allow-once", "name": format!("Permitir {text}"), "kind": "allow_once"},
                {"optionId": "reject", "name": "Rejeitar", "kind": "reject_once"},
            ],
        }),
    )
}

/// Um pedido de permissão para rodar um comando, com o texto em cada campo.
fn ask_command(script: Script, id: Value, text: &str) -> Script {
    ask_command_as(script, "sess-1", id, text)
}

/// Um pedido de permissão sobre uma tool call, com o texto no card.
fn ask_tool_call(script: Script, id: Value, text: &str) -> Script {
    script.request(
        id,
        "session/request_permission",
        json!({
            "sessionId": "sess-1",
            "title": "Editar o arquivo?",
            "subject": {"type": "tool_call", "toolCall": {
                "toolCallId": "call-1",
                "title": format!("cat {text}"),
                "rawInput": {"command": format!("cat {text}")},
            }},
            "options": [{"optionId": "allow-once", "name": "Permitir", "kind": "allow_once"}],
        }),
    )
}

/// Uma elicitation de formulário com o texto na mensagem e nos rótulos dos campos.
fn ask_form(script: Script, id: Value, text: &str) -> Script {
    script.request(
        id,
        "elicitation/create",
        json!({
            "sessionId": "sess-1",
            "mode": "form",
            "message": format!("Confirme {text}"),
            "requestedSchema": {
                "type": "object",
                "properties": {"token": {
                    "type": "string",
                    "title": format!("Token {text}"),
                    "description": format!("O valor de {text}"),
                }},
                "required": ["token"],
            },
        }),
    )
}

/// Lê o turno até o próximo pedido, guardando os eventos que passam.
async fn until_request(handle: &mut TurnHandle, seen: &mut Vec<TurnEvent>) -> TurnEvent {
    loop {
        let event = next(handle).await.expect("o turno acabou sem o pedido");
        seen.push(event.clone());
        if matches!(event, TurnEvent::Permission(_) | TurnEvent::Elicitation(_)) {
            return event;
        }
    }
}

fn permission(event: TurnEvent) -> PermissionPrompt {
    let TurnEvent::Permission(prompt) = event else {
        panic!("esperava o pedido de permissão: {event:?}");
    };
    prompt
}

fn elicitation(event: TurnEvent) -> ElicitationPrompt {
    let TurnEvent::Elicitation(prompt) = event else {
        panic!("esperava a elicitation: {event:?}");
    };
    prompt
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_request_reaches_the_consumer_and_the_database_redacted() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_tool_call(
        ask_command(turn(), json!(7), &secrets()).response(json!(7)),
        json!(8),
        &secrets(),
    )
    .response(json!(8))
    .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, &format!("DB_PASSWORD={DOTENV}\n")).await;

    let mut handle = start(&env).await;
    let thread = handle.thread();
    let mut seen = Vec::new();
    let command = permission(until_request(&mut handle, &mut seen).await);
    let request = command.request().clone();
    command
        .answer(PermissionAnswer::Selected("allow-once".to_owned()))
        .unwrap();
    let card = permission(until_request(&mut handle, &mut seen).await);
    let card_request = card.request().clone();
    card.answer(PermissionAnswer::Dismissed).unwrap();
    let (events, _) = finish(handle).await;
    drop((command, card));

    for event in seen.iter().chain(&events) {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    let shown = markers();
    assert_eq!(request.title, format!("Rodar {shown}?"));
    assert_eq!(request.description, Some(format!("O agente leu {shown}")));
    assert!(
        matches!(
            &request.subject,
            Some(PermissionSubject::Command { command, .. }) if *command == format!("echo {shown}")
        ),
        "{:?}",
        request.subject
    );
    assert_eq!(request.options[0].name, format!("Permitir {shown}"));
    assert_eq!(request.options[0].option_id, "allow-once");
    let Some(PermissionSubject::ToolCall(patch)) = &card_request.subject else {
        panic!("esperava a tool call: {:?}", card_request.subject);
    };
    assert_eq!(patch.title, Patch::Set(format!("cat {shown}")));
    assert_eq!(
        patch.raw_input,
        Patch::Set(json!({"command": format!("cat {shown}")}))
    );
    assert!(!leaks(&transcript(&env, thread)));
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
    assert_eq!(
        fake.answers(&json!(8)),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_elicitation_reaches_the_consumer_redacted_and_the_answer_goes_as_given() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_form(turn(), json!("el-1"), &secrets())
        .response(json!("el-1"))
        .request(
            json!("el-2"),
            "elicitation/create",
            json!({
                "sessionId": "sess-1",
                "mode": "url",
                "elicitationId": "login-1",
                "url": format!("https://example.com/login?t={VAULT}"),
                "message": format!("Entre com {VAULT}"),
            }),
        )
        .response(json!("el-2"))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, &format!("DB_PASSWORD={DOTENV}\n")).await;

    let mut handle = start(&env).await;
    let thread = handle.thread();
    let mut seen = Vec::new();
    let form = elicitation(until_request(&mut handle, &mut seen).await);
    let request = form.request().clone();
    let typed: Map<String, Value> =
        std::iter::once(("token".to_owned(), json!(secrets()))).collect();
    form.answer(ElicitationAnswer::Accept(Some(typed))).unwrap();
    let page = elicitation(until_request(&mut handle, &mut seen).await);
    let page_request = page.request().clone();
    page.answer(ElicitationAnswer::Decline).unwrap();
    let (events, _) = finish(handle).await;
    drop((form, page));

    for event in seen.iter().chain(&events) {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    let shown = markers();
    assert_eq!(request.message, format!("Confirme {shown}"));
    let ElicitationMode::Form { schema } = &request.mode else {
        panic!("esperava o formulário: {:?}", request.mode);
    };
    assert_eq!(
        schema["properties"]["token"],
        json!({
            "type": "string",
            "title": format!("Token {shown}"),
            "description": format!("O valor de {shown}"),
        })
    );
    assert_eq!(schema["required"], json!(["token"]));
    assert_eq!(page_request.message, format!("Entre com {VAULT_MARKER}"));
    assert_eq!(
        page_request.mode,
        ElicitationMode::Url {
            elicitation_id: "login-1".to_owned(),
            url: format!("https://example.com/login?t={VAULT_MARKER}"),
        }
    );
    assert!(!leaks(&transcript(&env, thread)));
    assert_eq!(
        fake.answers(&json!("el-1")),
        [json!({"action": "accept", "content": {"token": secrets()}})]
    );
    assert_eq!(fake.answers(&json!("el-2")), [json!({"action": "decline"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_allowed_names_and_types_stay_in_the_requests() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_form(
        ask_command(turn(), json!(7), &secrets()).response(json!(7)),
        json!("el-1"),
        &secrets(),
    )
    .response(json!("el-1"))
    .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, &format!("DB_PASSWORD={DOTENV}\n")).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "redaction": { "allow": ["env:DB_PASSWORD", "pattern:github-token"] } })
            .to_string(),
    )
    .unwrap();

    let mut handle = start(&env).await;
    let mut seen = Vec::new();
    let command = permission(until_request(&mut handle, &mut seen).await);
    let request = command.request().clone();
    command.answer(PermissionAnswer::Dismissed).unwrap();
    let form = elicitation(until_request(&mut handle, &mut seen).await);
    let form_request = form.request().clone();
    form.answer(ElicitationAnswer::Cancel).unwrap();
    finish(handle).await;
    drop((command, form));

    let shown = format!("{VAULT_MARKER} {} {DOTENV}", github());
    assert_eq!(request.title, format!("Rodar {shown}?"));
    assert_eq!(form_request.message, format!("Confirme {shown}"));
}

/// Um segredo partido entre dois pedaços da mensagem em volta de um pedido sai como um marcador
/// só: o que o redator incremental segurava não se perde nem se duplica quando o pedido passa.
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_split_around_a_request_comes_out_as_one_marker_without_loss() {
    let server = TestServer::start().await;
    let (head, tail) = VAULT.split_at(9);
    let fake = FakeAgent::new([ask_command(
        Script::handshake()
            .new_session("sess-1", &[model_option("default")])
            .accept_prompt()
            .chunk("sess-1", "msg-1", &format!("Vi {head}")),
        json!(7),
        &secrets(),
    )
    .response(json!(7))
    .chunk("sess-1", "msg-1", &format!("{tail} no arquivo"))
    .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, &format!("DB_PASSWORD={DOTENV}\n")).await;

    let mut handle = start(&env).await;
    let thread = handle.thread();
    let mut seen = Vec::new();
    let command = permission(until_request(&mut handle, &mut seen).await);
    let request = command.request().clone();
    command
        .answer(PermissionAnswer::Selected("allow-once".to_owned()))
        .unwrap();
    let (events, _) = finish(handle).await;
    drop(command);

    for event in seen.iter().chain(&events) {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    assert_eq!(request.title, format!("Rodar {}?", markers()));
    let message: String = seen
        .iter()
        .chain(&events)
        .filter_map(|event| match event {
            TurnEvent::External(ExternalEvent::MessageChunk {
                content: ExternalContent::Text { text },
                ..
            }) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(message, format!("Vi {VAULT_MARKER} no arquivo"));
    let kept = transcript(&env, thread);
    assert!(!leaks(&kept), "{kept}");
    assert!(
        kept.contains(&format!("Vi {VAULT_MARKER} no arquivo")),
        "{kept}"
    );
}

/// Um pedido de permissão que vem da sessão de um subagente sobe para o turno da sessão mãe e
/// chega redigido como os demais; a resposta desce ao agente como foi dada.
#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_permission_request_arrives_redacted_and_the_answer_goes_as_given() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_command_as(
        Script::handshake()
            .new_session("sess-1", &[model_option("default")])
            .accept_prompt()
            .update(
                "sess-1",
                json!({
                    "sessionUpdate": "subagent_update",
                    "sessionId": "child-1",
                    "title": "Filho",
                    "state": {"state": "running"},
                }),
            ),
        "child-1",
        json!(7),
        &secrets(),
    )
    .response(json!(7))
    .update(
        "sess-1",
        json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "child-1",
            "state": {"state": "idle", "stopReason": "end_turn"},
        }),
    )
    .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, &format!("DB_PASSWORD={DOTENV}\n")).await;

    let mut handle = start(&env).await;
    let thread = handle.thread();
    let mut seen = Vec::new();
    let command = permission(until_request(&mut handle, &mut seen).await);
    let request = command.request().clone();
    command
        .answer(PermissionAnswer::Selected("allow-once".to_owned()))
        .unwrap();
    let (events, _) = finish(handle).await;
    drop(command);

    for event in seen.iter().chain(&events) {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    let shown = markers();
    assert_eq!(request.title, format!("Rodar {shown}?"));
    assert_eq!(request.description, Some(format!("O agente leu {shown}")));
    assert!(
        matches!(
            &request.subject,
            Some(PermissionSubject::Command { command, .. }) if *command == format!("echo {shown}")
        ),
        "{:?}",
        request.subject
    );
    assert_eq!(request.options[0].name, format!("Permitir {shown}"));
    assert!(!leaks(&transcript(&env, thread)));
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
}
