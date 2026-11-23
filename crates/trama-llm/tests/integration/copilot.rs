//! O provider GitHub Copilot: o token do login ou do ambiente, o endpoint da conta, a listagem
//! de modelos e a API de cada modelo (F17), com o GitHub e o Copilot simulados no servidor local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use common::copilot::{
    credentials, device_code, endpoint, from_now, listed, login, models, poll_error, provider,
    signed_in, stored, tokens,
};
use common::{MemoryKey, Reply, TestServer, anthropic, blocks, chat, collect, message, openai};
use serde_json::json;
use trama_core::{ContentBlock, FailureCategory, Purpose, Role, StopReason};
use trama_llm::copilot::Copilot;
use trama_llm::credentials::Credentials;
use trama_llm::login::DeviceCode;
use trama_llm::{
    Api, CancellationToken, Model, Outcome, Provider, Request, RetryPolicy, StreamEnd, StreamEvent,
};

const HOUR: Duration = Duration::from_secs(3600);

#[tokio::test]
async fn the_models_are_listed_from_the_copilot_api_with_the_login_token() {
    let server = TestServer::start().await;
    server.reply(models(vec![listed(
        "gpt-6-copilot",
        &["/chat/completions"],
    )]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let listed = provider(&server, &credentials).models().await.unwrap();

    assert_eq!(
        listed,
        vec![Model {
            display_name: "Modelo gpt-6-copilot".to_owned(),
            context_window: Some(200_000),
            max_output_tokens: Some(64_000),
            output_in_window: true,
            api: Some(Api::ChatCompletions),
            ..Model::new("gpt-6-copilot")
        }]
    );
    let request = &server.requests()[0];
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/models");
    assert_eq!(request.header("authorization"), Some("Bearer ghu_acesso"));
}

/// O provider com o login guardado em `credentials` e estas variáveis de ambiente.
fn with_env(
    server: &TestServer,
    dir: &tempfile::TempDir,
    variables: &[(&'static str, &'static str)],
) -> (Arc<Credentials>, Copilot) {
    let variables: HashMap<&'static str, &'static str> = variables.iter().copied().collect();
    let credentials = Arc::new(
        Credentials::new(dir.path(), MemoryKey::empty())
            .with_env(move |name| variables.get(name).map(|value| (*value).to_owned())),
    );
    let provider = provider(server, &credentials);
    (credentials, provider)
}

#[tokio::test]
async fn gh_copilot_token_goes_ahead_of_the_stored_login_and_finds_its_endpoint() {
    let server = TestServer::start().await;
    server.reply(endpoint(&server.base_url()));
    server.reply(models(vec![]));
    let dir = tempfile::tempdir().unwrap();
    let (credentials, provider) = with_env(
        &server,
        &dir,
        &[
            ("GH_COPILOT_TOKEN", "gho_do_ambiente"),
            ("GITHUB_COPILOT_TOKEN", "gho_segundo"),
        ],
    );
    signed_in(&server, &credentials, "ghu_guardado", HOUR);

    provider.models().await.unwrap();

    let requests = server.requests();
    let sent: Vec<_> = requests
        .iter()
        .map(|request| (request.path.as_str(), request.header("authorization")))
        .collect();
    assert_eq!(
        sent,
        [
            ("/graphql", Some("Bearer gho_do_ambiente")),
            ("/models", Some("Bearer gho_do_ambiente")),
        ]
    );
}

#[tokio::test]
async fn github_copilot_token_also_goes_ahead_of_the_stored_login() {
    let server = TestServer::start().await;
    server.reply(endpoint(&server.base_url()));
    server.reply(models(vec![]));
    let dir = tempfile::tempdir().unwrap();
    let (credentials, provider) =
        with_env(&server, &dir, &[("GITHUB_COPILOT_TOKEN", "gho_segundo")]);
    signed_in(&server, &credentials, "ghu_guardado", HOUR);

    provider.models().await.unwrap();

    assert_eq!(
        server.requests()[1].header("authorization"),
        Some("Bearer gho_segundo")
    );
}

#[tokio::test]
async fn without_a_login_or_a_token_the_request_fails_as_authentication_without_reaching_github() {
    let server = TestServer::start().await;
    let (_dir, credentials) = credentials();

    let failure = provider(&server, &credentials).models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(
        failure.message,
        "nenhum login do GitHub Copilot: entre com o código do GitHub ou defina GH_COPILOT_TOKEN"
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_token_less_than_300_s_from_expiring_is_renewed_directly_on_github() {
    let server = TestServer::start().await;
    server.reply(tokens("ghu_novo", "ghr_nova", 28_800));
    server.reply(models(vec![]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_velho", Duration::from_secs(290));

    provider(&server, &credentials).models().await.unwrap();

    let requests = server.requests();
    let refresh = &requests[0];
    assert_eq!(refresh.path, "/login/oauth/access_token");
    assert_eq!(refresh.header("accept"), Some("application/json"));
    assert_eq!(
        refresh.form().into_iter().collect::<Vec<_>>(),
        [
            ("client_id".to_owned(), "6e3a0413e62d19d75ff1".to_owned()),
            ("grant_type".to_owned(), "refresh_token".to_owned()),
            ("refresh_token".to_owned(), "ghr_renovacao".to_owned()),
        ]
    );
    assert_eq!(requests[1].header("authorization"), Some("Bearer ghu_novo"));
    let kept = stored(&credentials);
    assert_eq!(kept.refresh_token, "ghr_nova");
    assert_eq!(kept.access_token.as_deref(), Some("ghu_novo"));
    assert!(kept.expires_at.unwrap() > from_now(Duration::from_secs(28_000)));
    assert_eq!(kept.issuer_url.as_deref(), Some(server.base_url().as_str()));
    assert_eq!(kept.api_url.as_deref(), Some(server.base_url().as_str()));
}

#[tokio::test]
async fn a_token_more_than_300_s_from_expiring_is_used_without_renewing() {
    let server = TestServer::start().await;
    server.reply(models(vec![]));
    let (_dir, credentials) = credentials();
    signed_in(
        &server,
        &credentials,
        "ghu_valido",
        Duration::from_secs(310),
    );

    provider(&server, &credentials).models().await.unwrap();

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer ghu_valido")
    );
}

#[tokio::test]
async fn a_refresh_github_refuses_fails_as_authentication_and_asks_to_sign_in_again() {
    let server = TestServer::start().await;
    server.reply(poll_error("bad_refresh_token"));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_velho", Duration::ZERO);

    let failure = provider(&server, &credentials).models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(
        failure.message,
        "o login do GitHub Copilot expirou ou foi revogado; entre de novo: descrição de \
         bad_refresh_token (bad_refresh_token)"
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        stored(&credentials).access_token.as_deref(),
        Some("ghu_velho")
    );
}

#[tokio::test]
async fn two_requests_at_once_with_an_expiring_token_renew_it_once() {
    let server = TestServer::start().await;
    server.reply(tokens("ghu_novo", "ghr_nova", 28_800));
    server.reply(models(vec![]));
    server.reply(models(vec![]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_velho", Duration::ZERO);
    let provider = provider(&server, &credentials);

    let (first, second) = tokio::join!(provider.models(), provider.models());

    first.unwrap();
    second.unwrap();
    let paths: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(paths, ["/login/oauth/access_token", "/models", "/models"]);
}

#[tokio::test]
async fn the_environment_token_finds_its_endpoint_once() {
    let server = TestServer::start().await;
    server.reply(endpoint(&server.base_url()));
    server.reply(models(vec![]));
    server.reply(models(vec![]));
    let dir = tempfile::tempdir().unwrap();
    let (_credentials, provider) = with_env(&server, &dir, &[("GH_COPILOT_TOKEN", "gho_1")]);

    provider.models().await.unwrap();
    provider.clone().models().await.unwrap();

    let paths: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(paths, ["/graphql", "/models", "/models"]);
}

#[tokio::test]
async fn after_signing_out_the_provider_no_longer_has_a_token() {
    let server = TestServer::start().await;
    server.reply(models(vec![]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);
    let login = login(&server, &credentials);
    let provider = Copilot::new(login.clone()).with_retry(RetryPolicy::never());
    provider.models().await.unwrap();

    login.sign_out().await.unwrap();
    let failure = provider.models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn signing_in_again_replaces_the_token_the_provider_uses() {
    let server = TestServer::start().await;
    server.reply(models(vec![]));
    server.reply(device_code(&server, 1));
    server.reply(tokens("ghu_outra_conta", "ghr_outra", 28_800));
    server.reply(endpoint(&server.base_url()));
    server.reply(models(vec![]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_primeira_conta", HOUR);
    let login = login(&server, &credentials);
    let provider = Copilot::new(login.clone()).with_retry(RetryPolicy::never());
    provider.models().await.unwrap();

    login
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap();
    provider.models().await.unwrap();

    let last = server.requests().pop().unwrap();
    assert_eq!(last.header("authorization"), Some("Bearer ghu_outra_conta"));
}

/// O fim de um turno de uma mensagem da pessoa para `model`.
async fn turn(provider: &Copilot, model: &str) -> Vec<StreamEvent> {
    let request = Request::new(model, vec![message(Role::User, "oi")], 1024);
    collect(provider.stream(request, CancellationToken::new())).await
}

#[tokio::test]
async fn a_chat_completions_model_answers_on_the_copilot_endpoint_with_the_login_token() {
    let server = TestServer::start().await;
    server.reply(models(vec![listed(
        "gpt-6-copilot",
        &["/chat/completions"],
    )]));
    server.reply(Reply::sse(
        chat::role() + &chat::content("olá") + &chat::finish("stop") + &chat::done(),
    ));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let events = turn(&provider(&server, &credentials), "gpt-6-copilot").await;

    assert_eq!(
        events.last(),
        Some(&StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed {
                stop: StopReason::EndTurn
            },
            content: vec![ContentBlock::Text {
                text: "olá".to_owned()
            }],
            usage: None,
            attempts: vec![],
        }))
    );
    let requests = server.requests();
    let chat = &requests[1];
    assert_eq!(chat.method, "POST");
    assert_eq!(chat.path, "/chat/completions");
    assert_eq!(chat.header("authorization"), Some("Bearer ghu_acesso"));
    assert_eq!(chat.json()["model"], "gpt-6-copilot");
}

/// O texto do fim de um turno concluído.
fn answered(events: &[StreamEvent]) -> Vec<ContentBlock> {
    match events.last() {
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed { .. },
            content,
            ..
        })) => content.clone(),
        other => panic!("o turno não terminou concluído: {other:?}"),
    }
}

#[tokio::test]
async fn a_responses_model_answers_on_the_copilot_responses_endpoint() {
    let server = TestServer::start().await;
    server.reply(models(vec![listed("gpt-6-codex", &["/responses"])]));
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_1", &["olá"])
            + &openai::completed(
                "resp_1",
                json!([openai::message_json("msg_1", "olá")]),
                openai::usage_json(5, 0, 1),
            ),
    ));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let events = turn(&provider(&server, &credentials), "gpt-6-codex").await;

    assert_eq!(
        answered(&events),
        [ContentBlock::Text {
            text: "olá".to_owned()
        }]
    );
    let responses = &server.requests()[1];
    assert_eq!(responses.path, "/responses");
    assert_eq!(responses.header("authorization"), Some("Bearer ghu_acesso"));
    assert_eq!(responses.json()["model"], "gpt-6-codex");
}

#[tokio::test]
async fn a_messages_model_answers_on_the_copilot_messages_endpoint_with_the_token_as_bearer() {
    let server = TestServer::start().await;
    server.reply(models(vec![listed("claude-opus-5.5", &["/v1/messages"])]));
    server.reply(Reply::sse(
        anthropic::message_start("msg_1", 5)
            + &anthropic::text_block(0, &["olá"])
            + &anthropic::message_end("end_turn", 1),
    ));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let events = turn(&provider(&server, &credentials), "claude-opus-5.5").await;

    assert_eq!(
        answered(&events),
        [ContentBlock::Text {
            text: "olá".to_owned()
        }]
    );
    let messages = &server.requests()[1];
    assert_eq!(messages.path, "/v1/messages");
    assert_eq!(messages.header("authorization"), Some("Bearer ghu_acesso"));
    assert_eq!(messages.header("x-api-key"), None);
    // Sem raciocínio por orçamento, sem o beta de thinking intercalado.
    assert_eq!(messages.header("anthropic-beta"), None);
    assert_eq!(messages.json()["model"], "claude-opus-5.5");
}

#[tokio::test]
async fn a_model_with_several_apis_prefers_messages_then_responses_then_chat_completions() {
    let server = TestServer::start().await;
    server.reply(models(vec![
        listed(
            "claude-opus-5.5",
            &["/chat/completions", "/responses", "/v1/messages"],
        ),
        listed("gpt-6", &["/chat/completions", "/responses"]),
        listed("gpt-6-mini", &["/chat/completions"]),
        listed("o-desconhecido", &["/v2/qualquer"]),
    ]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let listed = provider(&server, &credentials).models().await.unwrap();

    let apis: Vec<_> = listed
        .iter()
        .map(|model| (model.id.as_str(), model.api))
        .collect();
    assert_eq!(
        apis,
        [
            ("claude-opus-5.5", Some(Api::Messages)),
            ("gpt-6", Some(Api::Responses)),
            ("gpt-6-mini", Some(Api::ChatCompletions)),
            ("o-desconhecido", None),
        ]
    );
}

#[tokio::test]
async fn the_listing_keeps_the_chat_models_of_the_picker_with_the_default_one_first() {
    let server = TestServer::start().await;
    let mut embeddings = listed("text-embedding-3", &[]);
    embeddings["capabilities"]["type"] = json!("embeddings");
    let mut hidden = listed("gpt-4o-antigo", &["/chat/completions"]);
    hidden["model_picker_enabled"] = json!(false);
    let mut disabled = listed("claude-bloqueado", &["/v1/messages"]);
    disabled["policy"]["state"] = json!("disabled");
    let mut without_policy = listed("gpt-6-mini", &["/chat/completions"]);
    without_policy.as_object_mut().unwrap().remove("policy");
    let mut default = listed("gpt-6", &["/responses"]);
    default["is_chat_default"] = json!(true);
    server.reply(models(vec![
        embeddings,
        hidden,
        disabled,
        without_policy,
        default,
    ]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let listed = provider(&server, &credentials).models().await.unwrap();

    let ids: Vec<_> = listed.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["gpt-6", "gpt-6-mini"]);
}

/// O `Trama/<versão>` com que o Trama se identifica (F20).
fn trama() -> String {
    format!("Trama/{}", env!("CARGO_PKG_VERSION"))
}

#[tokio::test]
async fn the_listing_carries_the_trama_identity_and_the_api_version_without_an_intent() {
    let server = TestServer::start().await;
    server.reply(models(vec![]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    provider(&server, &credentials).models().await.unwrap();

    let listing = &server.requests()[0];
    assert_eq!(listing.header("editor-version"), Some(trama().as_str()));
    assert_eq!(listing.header("user-agent"), Some(trama().as_str()));
    assert_eq!(listing.header("x-github-api-version"), Some("2025-10-01"));
    assert_eq!(listing.header("x-initiator"), None);
    assert_eq!(listing.header("openai-intent"), None);
    assert_eq!(listing.header("x-interaction-type"), None);
}

/// Os headers de iniciador e intenção do request de modelo de um turno com `request`.
async fn intent_headers(request: Request) -> [Option<String>; 3] {
    let server = TestServer::start().await;
    server.reply(models(vec![listed("gpt-6-mini", &["/chat/completions"])]));
    server.reply(Reply::sse(
        chat::role() + &chat::content("ok") + &chat::finish("stop") + &chat::done(),
    ));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    collect(provider(&server, &credentials).stream(request, CancellationToken::new())).await;

    let sent = &server.requests()[1];
    assert_eq!(sent.path, "/chat/completions");
    ["x-initiator", "x-interaction-type", "openai-intent"]
        .map(|name| sent.header(name).map(str::to_owned))
}

fn headers(initiator: &str, intent: &str) -> [Option<String>; 3] {
    [
        Some(initiator.to_owned()),
        Some(intent.to_owned()),
        Some(intent.to_owned()),
    ]
}

#[tokio::test]
async fn a_turn_the_person_starts_goes_as_user_and_one_that_answers_tools_goes_as_agent() {
    let asked = Request::new("gpt-6-mini", vec![message(Role::User, "oi")], 1024);
    let answering_tools = Request::new(
        "gpt-6-mini",
        vec![
            message(Role::User, "lista os arquivos"),
            blocks(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: "call_1".to_owned(),
                    name: "ls".to_owned(),
                    input: json!({}),
                }],
            ),
            blocks(
                Role::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: "call_1".to_owned(),
                    content: "Cargo.toml".to_owned(),
                    is_error: false,
                }],
            ),
        ],
        1024,
    );

    assert_eq!(
        intent_headers(asked).await,
        headers("user", "conversation-agent")
    );
    assert_eq!(
        intent_headers(answering_tools).await,
        headers("agent", "conversation-agent")
    );
}

#[tokio::test]
async fn a_turn_that_continues_after_the_assistant_goes_as_agent() {
    let continuing = Request::new(
        "gpt-6-mini",
        vec![
            message(Role::User, "explica o lib.rs"),
            message(Role::Assistant, "O lib.rs"),
        ],
        1024,
    );

    assert_eq!(
        intent_headers(continuing).await,
        headers("agent", "conversation-agent")
    );
}

#[tokio::test]
async fn a_summary_goes_as_agent_on_the_panel_and_a_commit_message_as_agent_on_other() {
    let mut summary = Request::new("gpt-6-mini", vec![message(Role::User, "resuma")], 1024);
    summary.purpose = Purpose::CompactionSummary;
    let mut commit = Request::new("gpt-6-mini", vec![message(Role::User, "o diff")], 1024);
    commit.purpose = Purpose::CommitMessage;

    assert_eq!(
        intent_headers(summary).await,
        headers("agent", "conversation-panel")
    );
    // Só o prompt que a pessoa acabou de mandar numa conversa vai como `user` (F33).
    assert_eq!(
        intent_headers(commit).await,
        headers("agent", "conversation-other")
    );
}

#[tokio::test]
async fn the_responses_and_messages_requests_carry_the_same_copilot_headers() {
    let server = TestServer::start().await;
    server.reply(models(vec![
        listed("gpt-6-codex", &["/responses"]),
        listed("claude-opus-5.5", &["/v1/messages"]),
    ]));
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_1", &["olá"])
            + &openai::completed(
                "resp_1",
                json!([openai::message_json("msg_1", "olá")]),
                openai::usage_json(5, 0, 1),
            ),
    ));
    server.reply(Reply::sse(
        anthropic::message_start("msg_1", 5)
            + &anthropic::text_block(0, &["olá"])
            + &anthropic::message_end("end_turn", 1),
    ));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);
    let provider = provider(&server, &credentials);

    turn(&provider, "gpt-6-codex").await;
    turn(&provider, "claude-opus-5.5").await;

    let requests = server.requests();
    for sent in &requests[1..] {
        assert_eq!(
            sent.header("editor-version"),
            Some(trama().as_str()),
            "{}",
            sent.path
        );
        assert_eq!(
            sent.header("user-agent"),
            Some(trama().as_str()),
            "{}",
            sent.path
        );
        assert_eq!(
            sent.header("x-github-api-version"),
            Some("2025-10-01"),
            "{}",
            sent.path
        );
        assert_eq!(sent.header("x-initiator"), Some("user"), "{}", sent.path);
        assert_eq!(
            sent.header("openai-intent"),
            Some("conversation-agent"),
            "{}",
            sent.path
        );
        assert_eq!(
            sent.header("x-interaction-type"),
            Some("conversation-agent"),
            "{}",
            sent.path
        );
    }
    let paths: Vec<_> = requests[1..]
        .iter()
        .map(|sent| sent.path.as_str())
        .collect();
    assert_eq!(paths, ["/responses", "/v1/messages"]);
}
