//! O uso dos pedidos auxiliares pela API do runtime (J19, J24): o título da thread, o modelo dos
//! hooks `prompt`, o resumo da compactação da thread e o Jev gravam cada request medido no
//! registro e na tabela diária, com o seu `purpose`, como as rodadas da conversa.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{
    block_start, delta, error_event, listed, listing, message_end, message_start, text_block,
};
use common::{Ending, Env, Reply, START, TestServer, finish, tool_use_block};
use jiff::tz::{TimeZone, offset};
use serde_json::{Value, json};
use trama_core::{CacheWriteSplit, HookEvent, PricingTier, Purpose, ThreadId, TokenUsage, TurnId};
use trama_db::{DailyUsage, RequestRound, RequestUsage};
use trama_runtime::{Prompt, Sent, TurnOutcome};

/// O uso sem cache, com a gravação vazia já dividida, como o registro o guarda.
const fn plain(input: u64, output: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read: 0,
        cache_write: 0,
        cache_write_split: Some(CacheWriteSplit {
            five_minutes: 0,
            one_hour: 0,
        }),
    }
}

const fn sao_paulo() -> TimeZone {
    TimeZone::fixed(offset(-3))
}

/// Um runtime de teste com o fuso fixo de São Paulo (UTC-3).
async fn env(server: &TestServer) -> Env {
    Env::with(server, |options| options.with_time_zone(sao_paulo())).await
}

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A resposta do pedido de título, com 40 tokens de entrada e 30 de saída.
fn title_reply() -> Reply {
    let json = json!({ "title": "Migra o banco", "summary": "Migração." }).to_string();
    Reply::sse(message_start("msg_t", 40) + &text_block(0, &[&json]) + &message_end("end_turn", 30))
}

fn records(env: &Env, thread: ThreadId) -> Vec<RequestUsage> {
    env.other_connection().request_usage(thread).unwrap()
}

/// Os registros da thread com o `purpose`.
fn of(records: &[RequestUsage], purpose: Purpose) -> Vec<RequestUsage> {
    records
        .iter()
        .filter(|record| record.purpose == purpose)
        .cloned()
        .collect()
}

/// As linhas da tabela diária com o `purpose`.
fn daily(env: &Env, purpose: Purpose) -> Vec<DailyUsage> {
    env.other_connection()
        .daily_usage()
        .unwrap()
        .into_iter()
        .filter(|row| row.purpose == purpose)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_title_of_a_new_thread_records_its_request_with_the_purpose_title() {
    let server = TestServer::start().await;
    server.reply(answer("Vou migrar."));
    server.side_reply(title_reply());
    let env = env(&server).await;

    let handle = env.start("Migre o banco").await;
    let thread = handle.thread();
    finish(handle).await;
    env.runtime.wait_titles().await;

    assert_eq!(
        of(&records(&env, thread), Purpose::Title),
        [RequestUsage {
            thread: Some(thread),
            round: None,
            attempt: 0,
            purpose: Purpose::Title,
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            usage: plain(40, 30),
            pricing_tier: PricingTier::Standard,
            requested_ttl: None,
            requested_at: START,
            local_day: "2025-11-16".to_owned(),
        }]
    );
    assert_eq!(
        daily(&env, Purpose::Title),
        [DailyUsage {
            local_day: "2025-11-16".to_owned(),
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            purpose: Purpose::Title,
            pricing_tier: PricingTier::Standard,
            currency: String::new(),
            acp_agent: false,
            request_count: 1,
            usage: plain(40, 30),
            cache_write_requests: 0,
            reported_cost: None,
        }]
    );
    assert_eq!(
        of(&records(&env, thread), Purpose::Conversation).len(),
        1,
        "a rodada da conversa continua com o seu registro"
    );
}

/// Começa uma thread com o prompt, espera o turno e o pedido de título e devolve a thread.
async fn titled(env: &Env, prompt: &str) -> ThreadId {
    let handle = env.start(prompt).await;
    let thread = handle.thread();
    finish(handle).await;
    env.runtime.wait_titles().await;
    thread
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retried_title_request_records_each_measured_attempt_once() {
    let server = TestServer::start().await;
    server.reply(answer("Vou migrar."));
    // A primeira tentativa cai depois de o provider informar o uso, e o provider refaz o pedido.
    server.side_reply(
        Reply::sse(
            message_start("msg_t", 40)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "{" })),
        )
        .ending(Ending::Cut),
    );
    server.side_reply(title_reply());
    let env = env(&server).await;

    let thread = titled(&env, "Migre o banco").await;

    assert_eq!(server.side_requests().len(), 2);
    let titles = of(&records(&env, thread), Purpose::Title);
    let attempts: Vec<_> = titles
        .iter()
        .map(|record| (record.attempt, record.usage))
        .collect();
    assert_eq!(attempts, [(0, plain(40, 1)), (1, plain(40, 30))]);
    let day = &daily(&env, Purpose::Title)[0];
    assert_eq!((day.request_count, day.usage), (2, plain(80, 31)));
    assert!(
        env.other_connection()
            .thread(thread)
            .unwrap()
            .title
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_request_that_fails_after_the_usage_records_the_partial() {
    let server = TestServer::start().await;
    server.reply(answer("Vou migrar."));
    server.side_reply(Reply::sse(
        message_start("msg_t", 40)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "{" }))
            + &error_event("invalid_request_error", "quebrou"),
    ));
    let env = env(&server).await;

    let thread = titled(&env, "Migre o banco").await;

    assert_eq!(
        of(&records(&env, thread), Purpose::Title)
            .iter()
            .map(|record| record.usage)
            .collect::<Vec<_>>(),
        [plain(40, 1)]
    );
    assert_eq!(daily(&env, Purpose::Title)[0].request_count, 1);
    assert_eq!(
        env.other_connection().thread(thread).unwrap().title,
        None,
        "a falha segue como antes: o título fica sem gravar"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_request_that_fails_before_the_usage_records_nothing() {
    let server = TestServer::start().await;
    server.reply(answer("Vou migrar."));
    // Sem roteiro, o pedido de título leva um 400, sem uso.
    let env = env(&server).await;

    let thread = titled(&env, "Migre o banco").await;

    assert_eq!(server.side_requests().len(), 1);
    assert_eq!(of(&records(&env, thread), Purpose::Title), []);
    assert_eq!(daily(&env, Purpose::Title), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_deletes_its_title_records_and_keeps_the_day() {
    let server = TestServer::start().await;
    server.reply(answer("Vou migrar."));
    server.side_reply(title_reply());
    let env = env(&server).await;

    let thread = titled(&env, "Migre o banco").await;
    assert_eq!(of(&records(&env, thread), Purpose::Title).len(), 1);
    env.runtime.delete_thread(thread).await.unwrap();

    assert_eq!(records(&env, thread), []);
    let day = &daily(&env, Purpose::Title)[0];
    assert_eq!((day.request_count, day.usage), (1, plain(40, 30)));
}

/// Grava na instância os hooks `prompt` do evento, um por texto, todos no mesmo grupo.
fn prompt_hooks(env: &Env, event: HookEvent, matcher: &str, prompts: &[&str]) {
    let handlers: Vec<Value> = prompts
        .iter()
        .map(|prompt| json!({ "type": "prompt", "prompt": prompt }))
        .collect();
    let settings =
        json!({ "hooks": { event.as_str(): [{ "matcher": matcher, "hooks": handlers }] } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// A decisão de um hook `prompt` que deixa seguir, com 20 tokens de entrada e 2 de saída.
fn allowed() -> Reply {
    let decision = json!({ "ok": true }).to_string();
    Reply::sse(
        message_start("msg_h", 20) + &text_block(0, &[&decision]) + &message_end("end_turn", 2),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_prompt_hook_records_its_request_with_the_thread_and_the_turn() {
    let server = TestServer::start().await;
    let env = env(&server).await;
    prompt_hooks(&env, HookEvent::Stop, "", &["Terminou? $ARGUMENTS"]);
    server.reply(answer("Pronto."));
    server.reply(allowed());

    let handle = env.start("Corrija o bug").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    let (_, outcome) = finish(handle).await;

    let hooks = of(&records(&env, thread), Purpose::HookPrompt);
    assert_eq!(
        hooks,
        [RequestUsage {
            thread: Some(thread),
            round: Some(RequestRound { turn, index: 0 }),
            attempt: 0,
            purpose: Purpose::HookPrompt,
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            usage: plain(20, 2),
            pricing_tier: PricingTier::Standard,
            requested_ttl: None,
            requested_at: START,
            local_day: "2025-11-16".to_owned(),
        }]
    );
    let day = &daily(&env, Purpose::HookPrompt)[0];
    assert_eq!((day.request_count, day.usage), (1, plain(20, 2)));
    assert_eq!(
        outcome.turn.usage,
        Some(plain(12, 3)),
        "o uso do turno segue só com a conversa"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_prompt_hooks_in_the_same_round_record_one_request_each() {
    let server = TestServer::start().await;
    let env = env(&server).await;
    prompt_hooks(
        &env,
        HookEvent::PreToolUse,
        "Bash",
        &["Pode rodar? $ARGUMENTS", "É seguro? $ARGUMENTS"],
    );
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": "true" }))
            + &message_end("tool_use", 5),
    ));
    server.reply(allowed());
    server.reply(allowed());
    server.reply(answer("Rodei."));

    let handle = env.start("Rode o comando").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    finish(handle).await;

    let hooks = of(&records(&env, thread), Purpose::HookPrompt);
    let rounds: Vec<_> = hooks
        .iter()
        .map(|record| (record.round, record.attempt, record.usage))
        .collect();
    let round = Some(RequestRound { turn, index: 0 });
    assert_eq!(rounds, [(round, 0, plain(20, 2)), (round, 0, plain(20, 2))]);
    assert_eq!(daily(&env, Purpose::HookPrompt)[0].request_count, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_hook_of_the_first_prompt_records_with_the_thread_before_it_is_born() {
    let server = TestServer::start().await;
    let env = env(&server).await;
    prompt_hooks(&env, HookEvent::UserPromptSubmit, "", &["Pode? $ARGUMENTS"]);
    server.reply(allowed());
    server.reply(answer("Pronto."));

    let handle = env.start("Corrija o bug").await;
    let thread = handle.thread();
    finish(handle).await;

    // O pedido saiu antes de a thread existir e guarda a thread assim mesmo, sem o turno.
    let hooks = of(&records(&env, thread), Purpose::HookPrompt);
    let found: Vec<_> = hooks
        .iter()
        .map(|record| (record.thread, record.round, record.usage))
        .collect();
    assert_eq!(found, [(Some(thread), None, plain(20, 2))]);
    let day = &daily(&env, Purpose::HookPrompt)[0];
    assert_eq!((day.request_count, day.usage), (1, plain(20, 2)));
}

/// Um modelo da listagem da Anthropic com esta janela de entrada.
fn with_window(id: &str, window: u64) -> Value {
    let mut model = listed(id, 32_000);
    model["max_input_tokens"] = json!(window);
    model
}

/// Roda o primeiro turno da thread no modelo com uma resposta longa, que leva o segundo turno a
/// compactar por resumo antes do request, e devolve a thread.
async fn long_thread(server: &TestServer, env: &Env, model: &str) -> ThreadId {
    server.reply(answer(&"palavra ".repeat(100_000 / 8)));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Escreva bastante").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    thread
}

/// Manda o prompt à thread, no modelo pedido, e espera o turno terminar.
async fn prompt(env: &Env, thread: ThreadId, model: Option<&str>) -> TurnOutcome {
    let mut prompt = Prompt::text("Continue");
    if let Some(model) = model {
        prompt = prompt.with_model(model.parse().unwrap());
    }
    let Sent::Started(handle) = env.runtime.prompt_thread(thread, prompt).await.unwrap() else {
        panic!("o prompt não abriu um turno");
    };
    finish(handle).await.1
}

/// Os registros do turno, com o `purpose`, a rodada e o uso de cada um.
fn of_turn(records: &[RequestUsage], turn: TurnId) -> Vec<(Purpose, Option<u32>, TokenUsage)> {
    records
        .iter()
        .filter(|record| record.round.is_some_and(|round| round.turn == turn))
        .map(|record| {
            (
                record.purpose,
                record.round.map(|round| round.index),
                record.usage,
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_thread_summary_records_as_compaction_summary_and_stays_in_the_turn_usage() {
    let server = TestServer::start().await;
    let env = env(&server).await;
    let model = "anthropic/claude-haiku-4-5";
    server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window("claude-haiku-4-5", 20_000)]),
    );
    let thread = long_thread(&server, &env, model).await;
    server.reply(Reply::sse(
        message_start("msg_s", 300)
            + &text_block(0, &["<summary>Resumo.</summary>"])
            + &message_end("end_turn", 40),
    ));
    server.reply(answer("Continuando."));

    let outcome = prompt(&env, thread, None).await;

    let turn = outcome.turn.id;
    let records = records(&env, thread);
    assert_eq!(
        of_turn(&records, turn),
        [
            (Purpose::CompactionSummary, Some(0), plain(300, 40)),
            (Purpose::Conversation, Some(0), plain(12, 3)),
        ]
    );
    let summary = of(&records, Purpose::CompactionSummary);
    assert_eq!(
        (
            summary[0].access_provider.as_str(),
            summary[0].model.as_str(),
            summary[0].requested_ttl
        ),
        ("anthropic", "claude-haiku-4-5", None)
    );
    assert_eq!(
        outcome.turn.usage,
        Some(plain(312, 43)),
        "o resumo segue no uso do turno, uma vez só"
    );
    let day = &daily(&env, Purpose::CompactionSummary)[0];
    assert_eq!((day.request_count, day.usage), (1, plain(300, 40)));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_before_the_request_on_a_native_provider_records_as_compaction_summary() {
    let server = TestServer::start().await;
    let env = env(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            with_window("claude-sonnet-5-5", 20_000),
        ]),
    );
    let thread = long_thread(&server, &env, "anthropic/claude-opus-5-5").await;
    server.reply(Reply::sse(
        message_start("msg_s", 300)
            + &text_block(0, &["<summary>Resumo.</summary>"])
            + &message_end("end_turn", 40),
    ));
    server.reply(answer("Continuando."));

    // A troca para um modelo de janela menor resume antes do request, num request à parte.
    let outcome = prompt(&env, thread, Some("anthropic/claude-sonnet-5-5")).await;

    assert_eq!(
        of_turn(&records(&env, thread), outcome.turn.id),
        [
            (Purpose::CompactionSummary, Some(0), plain(300, 40)),
            (Purpose::Conversation, Some(0), plain(12, 3)),
        ]
    );
    assert_eq!(outcome.turn.usage, Some(plain(312, 43)));
}
