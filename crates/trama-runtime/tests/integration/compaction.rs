//! A compactação da thread no turno de provider pela API do runtime (H18, H27): o gatilho pela
//! janela do modelo, a compactação nativa da Anthropic e da `OpenAI`, o resumo nos outros
//! providers e o marcador de onde os requests seguintes partem, com o transcript guardado inteiro.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{
    compaction_block, listed, listing, message_end, message_start, text_block, usage,
};
use common::{Ending, Env, Reply, TestServer, finish, openai, text_blocks, tool_use_block};
use serde_json::{Value, json};
use trama_core::{
    CompactionContent, CompactionMethod, NativeCompaction, Role, StopReason, ThreadId, TurnState,
};
use trama_runtime::{Prompt, TurnEvent, TurnOutcome};

/// Um modelo da Anthropic sem o beta de compactação: a thread nele é compactada por resumo.
const WITHOUT_NATIVE: &str = "claude-haiku-4-5";

/// O tamanho máximo do resumo.
const SUMMARY_LIMIT: usize = 64 * 1024;

/// O limite de tamanho do request.
const REQUEST_LIMIT: usize = 4 * 1024 * 1024;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A resposta que começa pela compactação nativa da Anthropic e segue com o texto.
fn compacted_answer(summary: &str, text: &str) -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some(summary))
            + &text_block(1, &[text])
            + &message_end("end_turn", 3),
    )
}

/// Um modelo da listagem da Anthropic com esta janela de entrada.
fn with_window(id: &str, window: u64) -> Value {
    let mut model = listed(id, 32_000);
    model["max_input_tokens"] = json!(window);
    model
}

/// Um modelo da listagem da Anthropic sem a janela de entrada.
fn without_window(id: &str) -> Value {
    let mut model = listed(id, 32_000);
    model.as_object_mut().unwrap().remove("max_input_tokens");
    model
}

/// Uma resposta longa, de uns `bytes` bytes.
fn long_text(bytes: usize) -> String {
    "palavra ".repeat(bytes / 8)
}

/// Abre a thread com o prompt no modelo e espera o turno terminar.
async fn start(env: &Env, text: &str, model: &str) -> (ThreadId, Vec<TurnEvent>, TurnOutcome) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text(text).with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;
    (thread, events, outcome)
}

/// O texto do único bloco de texto de uma mensagem do request.
fn text_of(message: &Value, block: usize) -> String {
    message["content"][block]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Os métodos das compactações que os eventos do turno avisaram.
fn compactions(events: &[TurnEvent]) -> Vec<CompactionMethod> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Compacted { method } => Some(*method),
            _ => None,
        })
        .collect()
}

/// Manda o prompt à thread, no modelo pedido, e espera o turno terminar.
async fn prompt(
    env: &Env,
    thread: ThreadId,
    text: &str,
    model: Option<&str>,
) -> (Vec<TurnEvent>, TurnOutcome) {
    let mut prompt = Prompt::text(text);
    if let Some(model) = model {
        prompt = prompt.with_model(model.parse().unwrap());
    }
    finish(
        env.runtime
            .prompt_thread(thread, prompt)
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await
}

fn assert_completed(outcome: &TurnOutcome) {
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        },
        "{outcome:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn anthropic_requests_ask_for_native_compaction_at_three_quarters_of_the_window() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            with_window("claude-sonnet-5-5", 200_000),
        ]),
    );
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));

    let first = env.start("Oi").await;
    let thread = first.thread();
    assert_completed(&finish(first).await.1);
    let (_, outcome) = prompt(&env, thread, "De novo", Some("anthropic/claude-sonnet-5-5")).await;

    assert_completed(&outcome);
    let requests = server.requests();
    let trigger = |index: usize| {
        let body = requests[index].json();
        assert_eq!(
            body["context_management"]["edits"][0]["type"],
            "compact_20260112"
        );
        body["context_management"]["edits"][0]["trigger"]["value"].clone()
    };
    assert_eq!(trigger(0), 750_000);
    assert_eq!(trigger(1), 150_000);
    assert!(
        requests[1]
            .header("anthropic-beta")
            .unwrap()
            .contains("compact-2026-01-12")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_native_compaction_is_a_marker_and_the_next_round_starts_from_it() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &text_block(1, &["Vou ler."])
            + &tool_use_block(2, "toolu_1", "list_directory", &json!({ "path": "." }))
            + &message_end("tool_use", 9),
    ));
    server.reply(answer("Pronto."));
    let env = Env::new(&server).await;

    let handle = env.start("Liste os arquivos").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Anthropic]);
    let second = common::without_checkout_path(&server.requests()[1].json());
    let messages = second["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{second}");
    assert_eq!(
        messages[0]["content"].as_array().unwrap()[..2],
        [
            json!({ "type": "compaction", "content": "Resumo da conversa." }),
            json!({ "type": "text", "text": "Vou ler." }),
        ]
    );
    assert_eq!(messages[0]["content"][2]["type"], "tool_use");
    assert_eq!(messages[1]["content"][0]["type"], "tool_result");
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let record = &transcript.turns[0];
    let roles: Vec<_> = common::conversation(&record.messages)
        .iter()
        .map(|message| message.role)
        .collect();
    assert_eq!(
        roles,
        [Role::User, Role::Assistant, Role::User, Role::Assistant],
        "o transcript guardado fica inteiro"
    );
    assert_eq!(record.compactions.len(), 1);
    let marker = &record.compactions[0];
    // O marcador vale até a última mensagem antes dele: o bloco `<checkout-path>` do turno (K40).
    assert_eq!(marker.through, record.messages[1].id);
    assert_eq!(
        marker.content,
        CompactionContent::Native {
            response_prefix: 0,
            native: NativeCompaction::Anthropic {
                content: "Resumo da conversa.".to_owned()
            }
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_turn_starts_from_the_native_marker() {
    let server = TestServer::start().await;
    server.reply(compacted_answer("Resumo da conversa.", "Primeira"));
    server.reply(answer("Segunda"));
    let env = Env::new(&server).await;
    let first = env.start("Oi").await;
    let thread = first.thread();
    finish(first).await;

    let (events, outcome) = prompt(&env, thread, "De novo", None).await;

    assert_completed(&outcome);
    assert!(compactions(&events).is_empty());
    assert_eq!(
        common::without_checkout_path(&server.requests()[1].json())["messages"],
        json!([
            { "role": "assistant", "content": [
                { "type": "compaction", "content": "Resumo da conversa." },
                { "type": "text", "text": "Primeira" },
            ] },
            { "role": "user", "content": [{ "type": "text", "text": "De novo" }] },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_compaction_in_an_attempt_that_was_retried_is_dropped() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(message_start("msg_1", 12) + &compaction_block(0, Some("Resumo perdido.")))
            .ending(Ending::Cut),
    );
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));
    let env = Env::new(&server).await;
    let first = env.start("Oi").await;
    let thread = first.thread();
    let (events, outcome) = finish(first).await;
    assert_completed(&outcome);
    assert!(compactions(&events).is_empty(), "{events:?}");

    prompt(&env, thread, "De novo", None).await;

    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[0].compactions.is_empty());
    assert_eq!(
        common::without_checkout_path(&server.requests()[2].json())["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Oi" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "Primeira" }] },
            { "role": "user", "content": [{ "type": "text", "text": "De novo" }] },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_compaction_in_a_turn_that_failed_is_dropped() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo perdido."))
            + &common::anthropic::error_event("invalid_request_error", "recusado"),
    ));
    let env = Env::new(&server).await;
    let first = env.start("Oi").await;
    let thread = first.thread();

    let (events, outcome) = finish(first).await;

    assert!(matches!(outcome.turn.state, TurnState::Failed { .. }));
    assert!(compactions(&events).is_empty());
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[0].compactions.is_empty());
    assert_eq!(
        common::conversation(&transcript.turns[0].messages)[0].content,
        text_blocks("Oi")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_without_native_compaction_gets_a_summary_when_the_request_reaches_the_trigger()
{
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    server.reply(answer(&long_text(100_000)));
    server.reply(answer("<summary>\nResumo da conversa.\n</summary>"));
    server.reply(answer("Continuando."));
    let (thread, events, outcome) = start(&env, "Escreva bastante", &model).await;
    assert_completed(&outcome);
    assert!(compactions(&events).is_empty());
    assert!(
        server.requests()[0]
            .json()
            .get("context_management")
            .is_none()
    );

    let (events, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    assert_eq!(
        outcome.turn.usage,
        Some(usage(24, 6).resolved(None)),
        "o resumo entra no uso"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    let summary = requests[1].json();
    assert!(summary.get("tools").is_none(), "{summary}");
    let asked = summary["messages"].as_array().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["role"], "user");
    let asked = text_of(&asked[0], 0);
    assert!(asked.contains("[person]\nEscreva bastante"), "{asked}");
    assert!(asked.contains("palavra palavra"));
    assert!(asked.ends_with(trama_llm::COMPACTION_PROMPT));
    assert!(
        !asked.contains("Continue"),
        "o prompt do turno fica literal"
    );
    let next = requests[2].json();
    let messages = next["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{next}");
    assert!(text_of(&messages[0], 0).ends_with("<summary>\nResumo da conversa.\n</summary>"));
    assert_eq!(
        messages[0]["content"][1],
        json!({ "type": "text", "text": "Continue" })
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        common::conversation(&transcript.turns[0].messages).len(),
        2,
        "o transcript guardado fica inteiro"
    );
    let marker = &transcript.turns[1].compactions[0];
    assert_eq!(
        marker.through,
        common::conversation(&transcript.turns[0].messages)[1].id
    );
    assert_eq!(
        marker.content,
        CompactionContent::Summary {
            text: "Resumo da conversa.".to_owned()
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_is_cut_at_64_kib() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    server.reply(answer(&long_text(100_000)));
    server.reply(answer(&format!(
        "<summary>{}</summary>",
        "é".repeat(40_000)
    )));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Escreva bastante", &model).await;

    prompt(&env, thread, "Continue", None).await;

    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let CompactionContent::Summary { text } = &transcript.turns[1].compactions[0].content else {
        panic!("a compactação não foi um resumo");
    };
    assert_eq!(text.len(), SUMMARY_LIMIT);
    assert_eq!(text.as_str(), "é".repeat(SUMMARY_LIMIT / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_summary_leaves_the_thread_whole() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    server.reply(answer(&long_text(100_000)));
    server.reply(common::anthropic::api_error(
        400,
        "invalid_request_error",
        "recusado",
    ));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Escreva bastante", &model).await;

    let (events, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    assert!(compactions(&events).is_empty());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::CompactionFailed { message } if message.contains("recusado"))),
        "{events:?}"
    );
    assert_eq!(
        common::without_checkout_path(&server.requests()[2].json())["messages"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[1].compactions.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_to_a_model_with_a_smaller_window_compacts_before_the_turn() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            with_window("claude-sonnet-5-5", 20_000),
        ]),
    );
    server.reply(answer(&long_text(100_000)));
    server.reply(answer("<summary>Resumo da conversa.</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Escreva bastante", "anthropic/claude-opus-5-5").await;

    let (events, outcome) = prompt(
        &env,
        thread,
        "Continue",
        Some("anthropic/claude-sonnet-5-5"),
    )
    .await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let requests = server.requests();
    let summary = requests[1].json();
    assert_eq!(summary["model"], "claude-sonnet-5-5");
    assert!(summary.get("context_management").is_none());
    let next = requests[2].json();
    let messages = next["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert!(text_of(&messages[0], 0).contains("Resumo da conversa."));
    assert_eq!(
        next["context_management"]["edits"][0]["trigger"]["value"], 50_000,
        "a compactação nativa segue pedida"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_over_4_mib_asks_the_native_compaction_at_the_lowest_trigger() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window("claude-opus-5-5", 2_000_000)]),
    );
    server.reply(answer(&long_text(REQUEST_LIMIT + 100_000)));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Escreva bastante", "anthropic/claude-opus-5-5").await;

    prompt(&env, thread, "Continue", None).await;

    let requests = server.requests();
    let trigger = |index: usize| {
        requests[index].json()["context_management"]["edits"][0]["trigger"]["value"].clone()
    };
    assert_eq!(trigger(0), 1_500_000);
    assert_eq!(trigger(1), 50_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_over_4_mib_gets_a_summary_even_without_the_window_of_the_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![without_window(WITHOUT_NATIVE)]),
    );
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    server.reply(answer(&format!(
        "Começo da resposta. {}",
        long_text(REQUEST_LIMIT + 100_000)
    )));
    server.reply(answer("<summary>Resumo da conversa.</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Escreva bastante", &model).await;

    let (events, _) = prompt(&env, thread, "Continue", None).await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let requests = server.requests();
    assert!(
        requests[1].body.len() < REQUEST_LIMIT,
        "o pedido de resumo cabe no limite"
    );
    let asked = text_of(
        &common::without_checkout_path(&requests[1].json())["messages"][0],
        0,
    );
    assert!(asked.contains("[person]\nEscreva bastante\n\n"), "{asked}");
    assert!(asked.contains("[agent]\nComeço da resposta."), "{asked}");
    assert!(asked.contains("part of the conversation omitted"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_keeps_the_conversation_when_input_and_output_share_the_window() {
    let server = TestServer::start().await;
    let base_url = server.base_url();
    let env = Env::with(&server, move |options| {
        options.with_env(common::without_agent(move |name| match name {
            "OPENROUTER_API_KEY" => Some("chave-openrouter".to_owned()),
            _ => None,
        }))
    })
    .await;
    let settings = json!({ "providers": { "openrouter": { "base_url": base_url } } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    server.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [{
        "id": "small", "context_length": 32_768,
        "top_provider": { "max_completion_tokens": 16_384 }
    }] }),
        ),
    );
    let answer = |text: &str| {
        Reply::sse(
            common::chat::role()
                + &common::chat::content(text)
                + &common::chat::finish("stop")
                + &common::chat::done(),
        )
    };
    server.reply(answer(&long_text(100_000)));
    server.reply(answer("<summary>Decisão mantida.</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Decisão: use SQLite", "openrouter/small").await;

    let (_, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    let summary = requests[1].json();
    let asked = summary["messages"][0]["content"].as_str().unwrap();
    assert!(asked.contains("Decisão: use SQLite"));
    assert!(asked.contains("palavra palavra"));
    assert!(requests[1].body.len() / 4 + 16_384 < 32_768);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_request_fits_after_json_escaping_the_conversation() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![without_window(WITHOUT_NATIVE)]),
    );
    server.reply(answer(&format!("Começo {} Fim", "\"\\\t".repeat(800_000))));
    server.reply(answer("<summary>Resumo.</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(
        &env,
        "Decisão mantida",
        &format!("anthropic/{WITHOUT_NATIVE}"),
    )
    .await;

    let (_, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[1].body.len() < REQUEST_LIMIT,
        "{} bytes",
        requests[1].body.len()
    );
    let asked = text_of(
        &common::without_checkout_path(&requests[1].json())["messages"][0],
        0,
    );
    assert!(asked.contains("Decisão mantida"));
    assert!(asked.contains("Começo"));
    assert!(asked.contains("Fim"));
    assert!(asked.contains("part of the conversation omitted"));
}

/// Um ambiente com a `OpenAI` no servidor local, por SSE, além da Anthropic.
async fn with_openai(server: &TestServer) -> Env {
    let base_url = server.base_url();
    let env = Env::with(server, move |options| {
        options.with_env(common::without_agent(move |name| match name {
            "ANTHROPIC_API_KEY" => Some(common::KEY.to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            "OPENAI_API_KEY" => Some("chave-openai".to_owned()),
            "TRAMA_DISABLE_OPENAI_WEBSOCKET" => Some("1".to_owned()),
            _ => None,
        }))
    })
    .await;
    let settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "catalog_url": server.base_url(),
    } } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    server.always("GET", "/models", openai::listing(&["gpt-5.5"]));
    env
}

/// A resposta da Responses que começa pela compactação do servidor e segue com o texto.
fn responses_compacted(text: &str) -> Reply {
    Reply::sse(
        openai::created("resp_1")
            + &openai::compaction_item(0, "cmp_1", "cifrado")
            + &openai::message_item(1, "msg_1", &[text])
            + &openai::completed(
                "resp_1",
                json!([
                    openai::compaction_json("cmp_1", "cifrado"),
                    openai::message_json("msg_1", text)
                ]),
                openai::usage_json(3, 0, 2),
            ),
    )
}

fn responses_answer(text: &str) -> Reply {
    Reply::sse(
        openai::created("resp_2")
            + &openai::message_item(0, "msg_2", &[text])
            + &openai::completed(
                "resp_2",
                json!([openai::message_json("msg_2", text)]),
                openai::usage_json(3, 0, 2),
            ),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn openai_requests_ask_for_the_server_compaction_and_the_next_turn_starts_from_its_item() {
    let server = TestServer::start().await;
    let env = with_openai(&server).await;
    server.reply(responses_compacted("Primeira"));
    server.reply(responses_answer("Segunda"));
    let (thread, events, outcome) = start(&env, "Oi", "openai/gpt-5.5").await;
    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Responses]);
    let context = env.runtime.context_usage(thread).await.unwrap();
    assert_eq!(context.breakdown.compaction, "cifrado".len() as u64);

    prompt(&env, thread, "De novo", None).await;

    let requests = server.requests();
    assert_eq!(
        requests[0].json()["context_management"],
        json!([{ "type": "compaction", "compact_threshold": 200_000 }])
    );
    assert_eq!(
        requests[1].json()["input"],
        json!([
            { "type": "compaction", "id": "cmp_1", "encrypted_content": "cifrado" },
            { "type": "message", "role": "assistant", "content": "Primeira" },
            { "type": "message", "role": "user", "content": "De novo" },
        ])
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        transcript.turns[0].compactions[0].content,
        CompactionContent::Native {
            response_prefix: 0,
            native: NativeCompaction::Responses {
                id: Some("cmp_1".to_owned()),
                encrypted_content: "cifrado".to_owned()
            }
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_that_cannot_read_the_marker_gets_the_whole_thread() {
    let server = TestServer::start().await;
    let env = with_openai(&server).await;
    server.reply(responses_compacted("Primeira"));
    server.reply(answer("Segunda"));
    let (thread, _, _) = start(&env, "Oi", "openai/gpt-5.5").await;

    prompt(&env, thread, "De novo", Some("anthropic/claude-opus-5-5")).await;

    assert_eq!(
        common::without_checkout_path(&server.requests()[1].json())["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Oi" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "Primeira" }] },
            { "role": "user", "content": [{ "type": "text", "text": "De novo" }] },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_anthropic_summary_opens_the_thread_as_text_in_another_provider() {
    let server = TestServer::start().await;
    let env = with_openai(&server).await;
    server.reply(compacted_answer("Resumo da conversa.", "Primeira"));
    server.reply(responses_answer("Segunda"));
    let (thread, _, _) = start(&env, "Oi", "anthropic/claude-opus-5-5").await;

    prompt(&env, thread, "De novo", Some("openai/gpt-5.5")).await;

    let input = server.requests()[1].json()["input"].clone();
    let items = input.as_array().unwrap();
    assert_eq!(items.len(), 3, "{input}");
    assert_eq!(items[0]["role"], "user");
    assert!(
        items[0]["content"]
            .as_str()
            .unwrap()
            .ends_with("<summary>\nResumo da conversa.\n</summary>")
    );
    assert_eq!(
        items[1..],
        [
            json!({ "type": "message", "role": "assistant", "content": "Primeira" }),
            json!({ "type": "message", "role": "user", "content": "De novo" }),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_agent_turn_is_not_compacted_by_the_runtime() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Feito.")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    server.reply(answer(&long_text(100_000)));
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    let (thread, _, _) = start(&env, "Escreva bastante", &model).await;

    let (events, outcome) = prompt(&env, thread, "Continue", Some("claude-agent/default")).await;

    assert_completed(&outcome);
    assert!(compactions(&events).is_empty(), "{events:?}");
    assert_eq!(server.requests().len(), 1, "nenhum pedido de resumo");
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(
        transcript
            .turns
            .iter()
            .all(|record| record.compactions.is_empty())
    );
}

/// Espera o servidor receber `count` requests, sem passar da paciência.
async fn received(server: &TestServer, count: usize) {
    tokio::time::timeout(common::PATIENCE, async {
        while server.requests().len() < count {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("o servidor não recebeu os requests a tempo");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_turn_during_the_summary_cancels_it_without_a_marker() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    server.reply(answer(&long_text(100_000)));
    server.reply(Reply::sse(message_start("msg_1", 12)).ending(Ending::Cut));
    server.reply(Reply::sse("").ending(Ending::Hang));
    let (thread, _, _) = start(&env, "Escreva bastante", &model).await;

    let handle = env
        .runtime
        .prompt_thread(thread, Prompt::text("Continue"))
        .await
        .unwrap()
        .started()
        .unwrap();
    // O retry comprova que o uso da primeira tentativa já foi recebido.
    received(&server, 3).await;
    handle.cancel();
    let (events, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(outcome.turn.usage, Some(usage(12, 1).resolved(None)));
    assert!(compactions(&events).is_empty());
    assert_eq!(server.requests().len(), 3, "o request do turno não sai");
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[1].compactions.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_summary_is_a_failed_compaction() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    server.reply(answer(&long_text(100_000)));
    server.reply(answer("<summary>  </summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(&env, "Escreva bastante", &model).await;

    let (events, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    assert!(
        events.contains(&TurnEvent::CompactionFailed {
            message: "o modelo não escreveu o resumo".to_owned()
        }),
        "{events:?}"
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[1].compactions.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_or_unfinished_summary_never_replaces_the_conversation() {
    for stop in ["refusal", "max_tokens", "tool_use"] {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        server.always(
            "GET",
            "/v1/models",
            listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
        );
        server.reply(answer(&long_text(100_000)));
        server.reply(Reply::sse(
            message_start("msg_summary", 12)
                + &text_block(0, &["<summary>Resposta incompleta"])
                + &message_end(stop, 3),
        ));
        server.reply(answer("Continuando."));
        let (thread, _, _) = start(
            &env,
            "Decisão original",
            &format!("anthropic/{WITHOUT_NATIVE}"),
        )
        .await;

        let (events, outcome) = prompt(&env, thread, "Continue", None).await;

        assert_completed(&outcome);
        assert_eq!(outcome.turn.usage, Some(usage(24, 6).resolved(None)));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TurnEvent::CompactionFailed { .. })),
            "{stop}"
        );
        let transcript = env.other_connection().load_transcript(thread).unwrap();
        assert!(transcript.turns[1].compactions.is_empty(), "{stop}");
        let sent = common::without_checkout_path(&server.requests()[2].json());
        assert_eq!(text_of(&sent["messages"][0], 0), "Decisão original");
        assert_eq!(text_of(&sent["messages"][1], 0), long_text(100_000));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_without_room_for_the_transcript_does_not_create_an_uninformed_summary() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 1_000)]),
    );
    server.reply(answer(&long_text(8_000)));
    server.reply(answer("<summary>Resposta sem contexto.</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(
        &env,
        "Decisão original",
        &format!("anthropic/{WITHOUT_NATIVE}"),
    )
    .await;

    let (events, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::CompactionFailed { .. }))
    );
    assert_eq!(server.requests().len(), 2);
    assert_eq!(
        text_of(
            &common::without_checkout_path(&server.requests()[1].json())["messages"][0],
            0
        ),
        "Decisão original"
    );
    assert!(
        env.other_connection()
            .load_transcript(thread)
            .unwrap()
            .turns[1]
            .compactions
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_existing_summary_is_compacted_again_when_the_new_window_cannot_hold_it() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            with_window(WITHOUT_NATIVE, 20_000),
            with_window("small", 8_000),
        ]),
    );
    server.reply(answer(&long_text(100_000)));
    server.reply(answer(&format!(
        "<summary>Decisão mantida {}</summary>",
        long_text(60_000)
    )));
    server.reply(common::anthropic::api_error(
        400,
        "invalid_request_error",
        "recusado",
    ));
    server.reply(answer("<summary>Resumo menor.</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _, _) = start(
        &env,
        "Decisão original",
        &format!("anthropic/{WITHOUT_NATIVE}"),
    )
    .await;
    let (_, failed) = prompt(&env, thread, "Continue", None).await;
    assert!(matches!(failed.turn.state, TurnState::Failed { .. }));

    let (events, outcome) = prompt(&env, thread, "Retome", Some("anthropic/small")).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let requests = server.requests();
    assert_eq!(requests.len(), 5);
    assert!(
        text_of(
            &common::without_checkout_path(&requests[3].json())["messages"][0],
            0
        )
        .contains("Decisão mantida")
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let previous = &transcript.turns[1].compactions[0];
    let current = &transcript.turns[2].compactions[0];
    assert_eq!(current.through, previous.through);
    assert_eq!(current.content.readable_summary(), Some("Resumo menor."));
    let sent = requests[4].json();
    assert!(text_of(&sent["messages"][0], 0).contains("Resumo menor."));
    assert!(!sent.to_string().contains("palavra palavra"));
}

#[tokio::test(flavor = "multi_thread")]
async fn native_compaction_in_the_middle_of_a_response_keeps_only_the_following_blocks() {
    let server = TestServer::start().await;
    let env = with_openai(&server).await;
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_before", &["Antes."])
            + &openai::reasoning_item(1, "rs_before", &[&["Raciocínio antigo."]], Some("antigo"))
            + &openai::compaction_item(2, "cmp_1", "cifrado")
            + &openai::message_item(3, "msg_after", &["Depois."])
            + &openai::completed(
                "resp_1",
                json!([
                    openai::message_json("msg_before", "Antes."),
                    openai::reasoning_json("rs_before", &["Raciocínio antigo."], Some("antigo")),
                    openai::compaction_json("cmp_1", "cifrado"),
                    openai::message_json("msg_after", "Depois."),
                ]),
                openai::usage_json(3, 0, 2),
            ),
    ));
    server.reply(responses_answer("Continuando."));
    let (thread, _, _) = start(&env, "Oi", "openai/gpt-5.5").await;

    let (_, outcome) = prompt(&env, thread, "Continue", None).await;

    assert_completed(&outcome);
    assert_eq!(
        server.requests()[1].json()["input"],
        json!([
            openai::compaction_json("cmp_1", "cifrado"),
            { "type": "message", "role": "assistant", "content": "Depois." },
            { "type": "message", "role": "user", "content": "Continue" },
        ])
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let reply = &common::conversation(&transcript.turns[0].messages)[1].content;
    assert_eq!(reply.len(), 3);
    assert_eq!(reply[0], text_blocks("Antes.")[0]);
    assert_eq!(reply[2], text_blocks("Depois.")[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_native_marker_covers_only_the_blocks_before_it_even_with_unused_indices() {
    for after in [false, true] {
        let server = TestServer::start().await;
        let env = with_openai(&server).await;
        let mut body = openai::created("resp_1")
            + &openai::event(
                json!({ "type": "response.output_item.done", "output_index": 0,
                "item": { "type": "future_item" } }),
            )
            + &openai::message_item(1, "msg_before", &["Antes."])
            + &openai::compaction_item(2, "cmp_old", "velho")
            + &openai::message_item(3, "msg_between", &["Entre."])
            + &openai::compaction_item(4, "cmp_last", "novo");
        if after {
            body += &openai::message_item(5, "msg_after", &["Depois."]);
        }
        body += &openai::completed("resp_1", json!([]), openai::usage_json(3, 0, 2));
        server.reply(Reply::sse(body));
        server.reply(responses_answer("Continuando."));
        let (thread, _, _) = start(&env, "Oi", "openai/gpt-5.5").await;

        prompt(&env, thread, "Continue", None).await;

        let mut expected = vec![openai::compaction_json("cmp_last", "novo")];
        if after {
            expected.push(json!({ "type": "message", "role": "assistant", "content": "Depois." }));
        }
        expected.push(json!({ "type": "message", "role": "user", "content": "Continue" }));
        assert_eq!(server.requests()[1].json()["input"], json!(expected));
        let transcript = env.other_connection().load_transcript(thread).unwrap();
        let record = &transcript.turns[0];
        assert_eq!(record.compactions.len(), 1);
        assert_eq!(record.compactions[0].content.response_prefix(), 2);
        assert_eq!(
            common::conversation(&record.messages)[1].content.len(),
            if after { 3 } else { 2 }
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn results_that_arrive_after_compaction_survive_even_when_the_call_was_compacted() {
    for keep_call in [false, true] {
        let server = TestServer::start().await;
        let env = with_openai(&server).await;
        let mut body = openai::created("resp_1")
            + &openai::function_call_item(0, "old_call", "list_directory", &["{}"])
            + &openai::compaction_item(1, "cmp_1", "cifrado")
            + &openai::message_item(2, "msg_after", &["Depois."]);
        if keep_call {
            body += &openai::function_call_item(3, "new_call", "list_directory", &["{}"]);
        }
        body += &openai::completed("resp_1", json!([]), openai::usage_json(3, 0, 2));
        server.reply(Reply::sse(body));
        server.reply(responses_answer("Pronto."));

        let (thread, _, outcome) = start(&env, "Liste os arquivos", "openai/gpt-5.5").await;

        assert_completed(&outcome);
        let sent = common::without_checkout_path(&server.requests()[1].json());
        let input = sent["input"].as_array().unwrap();
        assert_eq!(input[0], openai::compaction_json("cmp_1", "cifrado"));
        assert_eq!(
            input[1],
            json!({ "type": "message", "role": "assistant", "content": "Depois." })
        );
        assert!(
            !input
                .iter()
                .any(|item| item["type"] == "function_call" && item["call_id"] == "old_call")
        );
        assert_eq!(input.len(), if keep_call { 5 } else { 3 });
        let old_result = if keep_call { &input[3] } else { &input[2] };
        assert_eq!(old_result["type"], "function_call_output");
        assert_eq!(old_result["call_id"], "old_call");
        if keep_call {
            assert_eq!(input[2]["type"], "function_call");
            assert_eq!(input[2]["call_id"], "new_call");
            assert_eq!(input[4]["type"], "function_call_output");
            assert_eq!(input[4]["call_id"], "new_call");
        }
        let transcript = env.other_connection().load_transcript(thread).unwrap();
        assert!(common::conversation(&transcript.turns[0].messages)[1].content.iter().any(|block|
            matches!(block, trama_core::ContentBlock::ToolUse { id, .. } if id == "old_call")));
        assert!(common::conversation(&transcript.turns[0].messages)[2].content.iter().any(|block|
            matches!(block, trama_core::ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id == "old_call")));
    }
}
