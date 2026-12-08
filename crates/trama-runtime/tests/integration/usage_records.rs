//! O registro de uso dos turnos de provider pela API do runtime (J19, J20, J26, J41): cada
//! tentativa medida vira um registro com as duas parcelas da gravação de cache, soma na tabela
//! diária no dia local do request e entra no uso do turno sem contar duas vezes.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{
    block_start, cache_usage, delta, error_event, message_end, message_start, message_start_with,
    text_block,
};
use common::{
    Ending, Env, Piece, Reply, START, TestServer, chat, eventually, finish, next, openai,
    tool_use_block,
};
use jiff::tz::{TimeZone, offset};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{
    CacheTtl, CacheWriteSplit, PricingTier, Purpose, ThreadId, TokenUsage, TurnState,
};
use trama_db::{DailyUsage, RequestRound, RequestUsage};
use trama_runtime::{Prompt, Sent, TurnEvent};

const fn tokens(input: u64, output: u64, cache_read: u64, five: u64, hour: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read,
        cache_write: five + hour,
        cache_write_split: Some(CacheWriteSplit {
            five_minutes: five,
            one_hour: hour,
        }),
    }
}

/// O uso sem cache, com a gravação vazia já dividida.
const fn plain(input: u64, output: u64) -> TokenUsage {
    tokens(input, output, 0, 0, 0)
}

fn records(env: &Env, thread: ThreadId) -> Vec<RequestUsage> {
    env.other_connection().request_usage(thread).unwrap()
}

fn usages(records: &[RequestUsage]) -> Vec<TokenUsage> {
    records.iter().map(|record| record.usage).collect()
}

fn daily(env: &Env) -> Vec<DailyUsage> {
    env.other_connection().daily_usage().unwrap()
}

/// A soma do uso dos registros.
fn sum(records: &[RequestUsage]) -> Option<TokenUsage> {
    records
        .iter()
        .map(|record| record.usage)
        .reduce(TokenUsage::plus)
}

/// Um runtime de teste com o fuso fixo de São Paulo (UTC-3), no lugar do fuso do sistema.
async fn env(server: &TestServer) -> Env {
    Env::with(server, |options| options.with_time_zone(sao_paulo())).await
}

const fn sao_paulo() -> TimeZone {
    TimeZone::fixed(offset(-3))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_records_its_request_with_the_two_parcels_and_adds_it_to_the_day() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start_with("msg_1", cache_usage(100, 30, 50, Some((20, 30))))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 7),
    ));
    let env = env(&server).await;

    let handle = env.start("Oi").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    let (_, outcome) = finish(handle).await;

    let used = tokens(100, 7, 30, 20, 30);
    assert_eq!(outcome.turn.usage, Some(used));
    assert_eq!(
        records(&env, thread),
        [RequestUsage {
            thread: Some(thread),
            round: Some(RequestRound { turn, index: 0 }),
            attempt: 0,
            purpose: Purpose::Conversation,
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            usage: used,
            pricing_tier: PricingTier::Standard,
            // O cache do prompt da Anthropic pede 1 h por padrão.
            requested_ttl: Some(CacheTtl::OneHour),
            requested_at: START,
            // 17h UTC são 14h em São Paulo, no mesmo dia.
            local_day: "2025-11-16".to_owned(),
        }]
    );
    assert_eq!(
        daily(&env),
        [DailyUsage {
            local_day: "2025-11-16".to_owned(),
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            purpose: Purpose::Conversation,
            pricing_tier: PricingTier::Standard,
            currency: String::new(),
            acp_agent: false,
            request_count: 1,
            usage: used,
            cache_write_requests: 1,
            reported_cost: None,
        }]
    );
    let stored = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(stored.turns[0].turn.usage, Some(used));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_detail_and_without_a_requested_ttl_the_write_counts_as_five_minutes() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start_with("msg_1", cache_usage(100, 30, 50, None))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 7),
    ));
    let env = env(&server).await;
    let off = json!({ "providers": { "anthropic": { "prompt_cache": { "ttl": "off" } } } });
    fs::write(env.runtime.instance().settings(), off.to_string()).unwrap();

    let handle = env.start("Oi").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    let used = tokens(100, 7, 30, 50, 0);
    assert_eq!(outcome.turn.usage, Some(used));
    let records = records(&env, thread);
    assert_eq!(usages(&records), [used]);
    assert_eq!(records[0].requested_ttl, None);
    assert_eq!(daily(&env)[0].usage, used);
}

/// Um ambiente com só estas variáveis e com estas settings na instância.
async fn env_with(server: &TestServer, variables: &[(&str, &str)], settings: &Value) -> Env {
    let variables: Vec<(String, String)> = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    let env = Env::with(server, move |options| {
        options
            .with_time_zone(sao_paulo())
            .with_env(common::without_agent(move |name| {
                variables
                    .iter()
                    .find(|(variable, _)| variable == name)
                    .map(|(_, value)| value.clone())
            }))
    })
    .await;
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    env
}

/// Roda um turno numa thread nova com o modelo e devolve a thread e o uso do turno.
async fn turn(env: &Env, model: &str) -> (ThreadId, Option<TokenUsage>) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;
    (thread, outcome.turn.usage)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_responses_write_without_detail_counts_in_the_requested_ttl_of_one_hour() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "websocket_url": server.ws_url("/responses"),
        "catalog_url": server.base_url(),
    } } });
    let env = env_with(&server, &[("OPENAI_API_KEY", "chave-openai")], &settings).await;
    server.reply(openai::listing(&["gpt-5.5"]));
    server.reply(openai::catalog(vec![]));
    server.refuse_websocket(Reply::json(500, json!({ "error": "sem websocket" })));
    let usage = json!({
        "input_tokens": 100,
        "input_tokens_details": { "cached_tokens": 30, "cache_write_tokens": 20 },
        "output_tokens": 7,
        "output_tokens_details": { "reasoning_tokens": 0 },
        "total_tokens": 107
    });
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_1", &["Oi"])
            + &openai::completed(
                "resp_1",
                json!([openai::message_json("msg_1", "Oi")]),
                usage,
            ),
    ));

    let (thread, used) = turn(&env, "openai/gpt-5.5[effort=high]").await;

    // A entrada da Responses inclui a leitura e a gravação de cache; o Trama guarda o líquido. Sem
    // o detalhe, a gravação conta no TTL pedido, o de 1 h da `OpenAI` (J41).
    let expected = tokens(50, 7, 30, 0, 20);
    assert_eq!(used, Some(expected));
    let records = records(&env, thread);
    assert_eq!(usages(&records), [expected]);
    assert_eq!(records[0].requested_ttl, Some(CacheTtl::OneHour));
    assert_eq!(
        (
            records[0].access_provider.as_str(),
            records[0].model_provider.as_str(),
            records[0].model.as_str()
        ),
        ("openai", "openai", "gpt-5.5")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_model_through_opencode_records_opencode_and_the_vendor_anthropic() {
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    let settings = json!({ "providers": { "opencode-go": {
        "base_url": server.base_url(),
        "usage_url": format!("{}{}", server.base_url(), common::opencode::USAGE_PATH),
        "catalog_url": format!("{}{}", server.base_url(), common::opencode::CATALOG_PATH),
    } } });
    let env = env_with(&anthropic, &[("OPENCODE_GO_API_KEY", "sk-go")], &settings).await;
    let model = "claude-sonnet-5";
    server.reply(common::opencode::usage_ok());
    server.reply(common::opencode::listing(&[model]));
    server.reply(common::opencode::catalog(
        "opencode-go",
        "@ai-sdk/openai-compatible",
        json!({ model: common::opencode::catalog_model(model, model) }),
    ));
    server.reply(Reply::sse(
        chat::role()
            + &chat::content("Oi")
            + &chat::finish("stop")
            + &chat::data(json!({
                "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1_700_000_000,
                "model": model, "choices": [],
                "usage": {
                    "prompt_tokens": 100, "completion_tokens": 7, "total_tokens": 107,
                    "prompt_tokens_details": { "cached_tokens": 30, "cache_write_tokens": 20 }
                }
            }))
            + &chat::done(),
    ));

    let (thread, used) = turn(&env, &format!("opencode-go/{model}")).await;

    let expected = tokens(50, 7, 30, 20, 0);
    assert_eq!(used, Some(expected));
    let records = records(&env, thread);
    assert_eq!(usages(&records), [expected]);
    assert_eq!(
        (
            records[0].access_provider.as_str(),
            records[0].model_provider.as_str(),
            records[0].model.as_str()
        ),
        ("opencode-go", "anthropic", model)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retried_attempt_is_its_own_request_and_the_records_add_up_to_the_turn() {
    let server = TestServer::start().await;
    // Uma tentativa que cai antes de o provider informar uso não deixa registro.
    server.reply(Reply::sse("").ending(Ending::Cut));
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Cut),
    );
    server.reply(Reply::sse(
        message_start("msg_2", 12) + &text_block(0, &["Oi de novo"]) + &message_end("end_turn", 4),
    ));
    let env = env(&server).await;

    let handle = env.start("Oi").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    let (_, outcome) = finish(handle).await;

    assert_eq!(server.requests().len(), 3);
    let records = records(&env, thread);
    assert_eq!(usages(&records), [plain(12, 1), plain(12, 4)]);
    let rounds: Vec<_> = records
        .iter()
        .map(|record| (record.round, record.attempt))
        .collect();
    let round = Some(RequestRound { turn, index: 0 });
    assert_eq!(rounds, [(round, 0), (round, 1)]);
    assert_eq!(outcome.turn.usage, sum(&records));
    assert_eq!(outcome.turn.usage, Some(plain(24, 5)));
    let day = &daily(&env)[0];
    assert_eq!((day.request_count, day.usage), (2, plain(24, 5)));
}

fn tool_round(id: &str, input_tokens: u64) -> Reply {
    Reply::sse(
        message_start(id, input_tokens)
            + &tool_use_block(
                0,
                &format!("toolu_{id}"),
                "list_directory",
                &json!({ "path": "." }),
            )
            + &message_end("tool_use", 2),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_tools_starts_a_new_round_and_counts_each_attempt_once() {
    let server = TestServer::start().await;
    let cut = Arc::new(Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", "list_directory", &json!({ "path": "." })),
        )
        .then(Piece::Wait(Arc::clone(&cut)))
        .ending(Ending::Cut),
    );
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 3),
    ));
    let env = env(&server).await;

    let mut handle = env.start("Liste os arquivos").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    loop {
        let event = next(&mut handle)
            .await
            .expect("a primeira ferramenta deve terminar");
        if matches!(event, TurnEvent::ToolFinished { ref id, .. } if id == "toolu_1") {
            break;
        }
    }
    cut.notify_one();
    let (_, outcome) = finish(handle).await;

    let records = records(&env, thread);
    assert_eq!(usages(&records), [plain(10, 1), plain(10, 3)]);
    let rounds: Vec<_> = records
        .iter()
        .map(|record| (record.round.map(|round| round.index), record.attempt))
        .collect();
    assert_eq!(rounds, [(Some(0), 0), (Some(1), 0)]);
    assert!(
        records
            .iter()
            .all(|record| record.round.unwrap().turn == turn)
    );
    assert_eq!(outcome.turn.usage, sum(&records));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_fails_mid_round_keeps_the_finished_rounds_and_the_reported_partial() {
    let server = TestServer::start().await;
    server.reply(tool_round("msg_1", 10));
    server.reply(Reply::sse(
        message_start("msg_2", 20)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Meio" }))
            + &error_event("invalid_request_error", "quebrou"),
    ));
    let env = env(&server).await;

    let handle = env.start("Liste os arquivos").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert!(matches!(outcome.turn.state, TurnState::Failed { .. }));
    let records = records(&env, thread);
    assert_eq!(usages(&records), [plain(10, 2), plain(20, 1)]);
    assert_eq!(outcome.turn.usage, Some(plain(30, 3)));
    let stored = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(stored.turns[0].turn.usage, Some(plain(30, 3)));
    let day = &daily(&env)[0];
    assert_eq!((day.request_count, day.usage), (2, plain(30, 3)));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_mid_stream_records_the_partial_usage() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Hang),
    );
    let env = env(&server).await;

    let mut handle = env.start("Oi").await;
    let thread = handle.thread();
    assert!(matches!(
        next(&mut handle).await,
        Some(TurnEvent::Text { .. })
    ));
    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(usages(&records(&env, thread)), [plain(12, 1)]);
    assert_eq!(outcome.turn.usage, Some(plain(12, 1)));
    assert_eq!(daily(&env)[0].request_count, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_paused_at_the_usage_limit_keeps_the_turn_usage_and_the_round_records() {
    let server = TestServer::start().await;
    server.reply(tool_round("msg_1", 10));
    server.reply(
        common::anthropic::api_error(429, "rate_limit_error", "limite de uso")
            .header("retry-after", "3600"),
    );
    let env = Env::with(&server, |options| {
        options
            .with_time_zone(sao_paulo())
            .with_resume_check(std::time::Duration::from_millis(10))
    })
    .await;

    let mut handle = env.start("Liste os arquivos").await;
    let thread = handle.thread();
    let resume_at = loop {
        if let Some(TurnEvent::Waiting { resume_at }) = next(&mut handle).await {
            break resume_at;
        }
    };
    let paused = eventually(&env.other_connection(), thread, |transcript| {
        transcript.turns[0].turn.state == TurnState::Waiting { resume_at }
    });

    assert_eq!(paused.turns[0].turn.usage, Some(plain(10, 2)));
    assert_eq!(usages(&records(&env, thread)), [plain(10, 2)]);
    handle.cancel();
    finish(handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_local_day_is_the_date_in_the_zone_at_the_request_and_stays_when_the_zone_changes() {
    let server = TestServer::start().await;
    for id in ["msg_1", "msg_2", "msg_3"] {
        server.reply(Reply::sse(
            message_start(id, 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
        ));
    }
    let env = env(&server).await;
    // START é 2025-11-16T17:00Z; 02:59Z do dia 17 são 23h59 do dia 16 em São Paulo.
    let minute = 60_000;
    env.clock.advance(9 * 60 * minute + 59 * minute);
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;
    env.clock.advance(2 * minute);
    let Sent::Started(handle) = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap()
    else {
        panic!("o prompt não abriu um turno");
    };
    finish(handle).await;

    let days: Vec<_> = records(&env, thread)
        .into_iter()
        .map(|record| record.local_day)
        .collect();
    assert_eq!(days, ["2025-11-16", "2025-11-17"]);
    let daily_days: Vec<_> = daily(&env).into_iter().map(|row| row.local_day).collect();
    assert_eq!(daily_days, ["2025-11-16", "2025-11-17"]);

    let utc = env
        .other_runtime(&server, |options| options.with_time_zone(TimeZone::UTC))
        .await;
    let Sent::Started(handle) = utc
        .prompt_thread(thread, Prompt::text("Em UTC"))
        .await
        .unwrap()
    else {
        panic!("o prompt não abriu um turno");
    };
    finish(handle).await;
    let days: Vec<_> = records(&env, thread)
        .into_iter()
        .map(|record| record.local_day)
        .collect();
    // O mesmo instante, 03:01Z, é dia 17 nos dois fusos; os dias gravados antes não mudam.
    assert_eq!(days, ["2025-11-16", "2025-11-17", "2025-11-17"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_deletes_its_records_and_keeps_the_day() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
    ));
    let env = env(&server).await;

    let (_, outcome) = finish(env.start("Oi").await).await;
    let thread = outcome.turn.thread_id;
    assert_eq!(records(&env, thread).len(), 1);
    env.runtime.delete_thread(thread).await.unwrap();

    assert_eq!(records(&env, thread), []);
    let day = &daily(&env)[0];
    assert_eq!((day.request_count, day.usage), (1, plain(12, 1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tracking_starts_empty_at_the_first_opening() {
    let server = TestServer::start().await;
    let env = env(&server).await;

    let state = env.other_connection().usage_state().unwrap();
    assert_eq!(state.tracking_since, START);
    assert_eq!(state.last_prune_day, None);
    assert_eq!(daily(&env), []);
}
