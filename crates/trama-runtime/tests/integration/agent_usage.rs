//! O uso dos turnos de agente ACP pela API do runtime (J25, J41, J43): os tokens do `_meta` ou do
//! `usage` do fim do prompt viram registros por modelo, e o custo acumulado da sessão grava a
//! diferença sobre a base da sessão, que fica no banco.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
// Os custos esperados são somas exatas.
#![allow(clippy::float_cmp)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, START, TestServer, finish};
use jiff::tz::{TimeZone, offset};
use serde_json::{Value, json};
use trama_core::{CacheWriteSplit, PricingTier, Purpose, ThreadId, TokenUsage, TurnState};
use trama_db::{AgentTurnCost, DailyUsage, RequestRound, RequestUsage};
use trama_runtime::{
    CostQuality, ModelSpec, Prompt, Runtime, UsageGaps, UsageGrouping, UsageReport,
};

/// O dia local de [`START`] em São Paulo.
const DAY: &str = "2025-11-16";

/// Um turno do agente na sessão `sess-1`: os `updates` e o `idle` com estes campos a mais.
fn turn(script: Script, updates: &[Value], idle: Value) -> Script {
    let mut script = script.accept_prompt();
    for update in updates {
        script = script.update("sess-1", update.clone());
    }
    let mut end =
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    if let (Value::Object(end), Value::Object(idle)) = (&mut end, idle) {
        end.extend(idle);
    }
    script.update("sess-1", end)
}

fn opened() -> Script {
    Script::handshake().new_session("sess-1", &[model_option("default")])
}

fn cost(amount: f64) -> Value {
    json!({
        "sessionUpdate": "usage_update", "used": 10, "size": 100,
        "cost": {"amount": amount, "currency": "USD"},
    })
}

/// O `_meta` com os tokens de entrada e de saída de cada modelo, em `quota.model_usage`.
fn meta(models: &[(&str, u64, u64)]) -> Value {
    let models: Vec<Value> = models
        .iter()
        .map(|(model, input, output)| {
            json!({"model": model, "token_count": {"inputTokens": input, "outputTokens": output}})
        })
        .collect();
    json!({"_meta": {"quota": {"model_usage": models}}})
}

fn end_usage(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Value {
    json!({"usage": {
        "totalTokens": input + output + cache_read + cache_write,
        "inputTokens": input, "outputTokens": output,
        "cachedReadTokens": cache_read, "cachedWriteTokens": cache_write,
    }})
}

async fn env(server: &TestServer, fake: &FakeAgent) -> Env {
    Env::with_agent_and(server, fake, |options| {
        options.with_time_zone(TimeZone::fixed(offset(-3)))
    })
    .await
}

/// Abre uma thread com o Claude Agent e roda o primeiro turno até o fim.
async fn first_turn(env: &Env) -> ThreadId {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let (_, outcome) = finish(handle).await;
    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{:?}",
        outcome.turn.state
    );
    outcome.turn.thread_id
}

async fn next_turn(runtime: &Runtime, thread: ThreadId) {
    let handle = runtime
        .prompt_thread(thread, Prompt::text("Continua"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(handle).await;
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
}

/// O uso sem detalhe do TTL, com a gravação de cache em 5 min.
const fn tokens(input: u64, output: u64, cache_read: u64, five: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read,
        cache_write: five,
        cache_write_split: Some(CacheWriteSplit {
            five_minutes: five,
            one_hour: 0,
        }),
    }
}

fn amounts(costs: &[AgentTurnCost]) -> Vec<(String, f64)> {
    costs
        .iter()
        .map(|cost| (cost.currency.clone(), (cost.amount * 1e6).round() / 1e6))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_meta_tokens_become_one_record_per_model_with_the_vendor_or_the_agent() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([turn(
        opened(),
        &[],
        meta(&[("claude-opus-5-5[1m]", 1200, 80), ("modelo-proprio", 30, 2)]),
    )]);
    let env = env(&server, &fake).await;

    let thread = first_turn(&env).await;

    let db = env.other_connection();
    let records = db.request_usage(thread).unwrap();
    let turn = db.load_transcript(thread).unwrap().turns[0].turn.id;
    let record = |attempt, provider: &str, model: &str, input, output| RequestUsage {
        thread: Some(thread),
        round: Some(RequestRound { turn, index: 0 }),
        attempt,
        purpose: Purpose::Conversation,
        access_provider: "claude-agent".to_owned(),
        metered_api: false,
        model_provider: provider.to_owned(),
        model: model.to_owned(),
        usage: tokens(input, output, 0, 0),
        pricing_tier: PricingTier::Standard,
        requested_ttl: None,
        requested_at: START,
        local_day: DAY.to_owned(),
    };
    assert_eq!(
        records,
        [
            record(0, "anthropic", "claude-opus-5-5", 1200, 80),
            record(1, "claude-agent", "modelo-proprio", 30, 2),
        ]
    );
    let daily: Vec<(String, String, u64, u64)> = db
        .daily_usage()
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.model_provider,
                row.model,
                row.request_count,
                row.usage.input,
            )
        })
        .collect();
    assert_eq!(
        daily,
        [
            (
                "anthropic".to_owned(),
                "claude-opus-5-5".to_owned(),
                1,
                1200
            ),
            (
                "claude-agent".to_owned(),
                "modelo-proprio".to_owned(),
                1,
                30
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_end_usage_counts_in_the_turn_model_only_without_meta() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[], end_usage(40, 7, 100, 20));
    let script = turn(
        script,
        &[],
        json!({
            "_meta": {"quota": {"model_usage": [{"model": "claude-opus-5-5", "token_count": {
                "inputTokens": 900, "outputTokens": 12,
                "cachedInputTokens": 4000, "cachedWriteTokens": 60,
            }}]}},
            "usage": {"totalTokens": 50, "inputTokens": 40, "outputTokens": 10},
        }),
    );
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;

    let thread = first_turn(&env).await;
    next_turn(&env.runtime, thread).await;

    let records: Vec<(String, TokenUsage)> = env
        .other_connection()
        .request_usage(thread)
        .unwrap()
        .into_iter()
        .map(|record| (record.model, record.usage))
        .collect();
    assert_eq!(
        records,
        [
            ("default".to_owned(), tokens(40, 7, 100, 20)),
            ("claude-opus-5-5".to_owned(), tokens(900, 12, 4000, 60)),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_turn_records_the_difference_of_the_session_cost_and_a_lower_total_counts_whole() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[cost(0.5)], meta(&[("claude-opus-5-5", 10, 0)]));
    let script = turn(script, &[cost(0.6), cost(1.25)], json!({}));
    let script = turn(script, &[cost(0.25)], json!({}));
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;

    let thread = first_turn(&env).await;
    next_turn(&env.runtime, thread).await;
    next_turn(&env.runtime, thread).await;

    let db = env.other_connection();
    let costs = db.agent_turn_costs(thread).unwrap();
    assert_eq!(
        amounts(&costs),
        [
            ("USD".to_owned(), 0.5),
            ("USD".to_owned(), 0.75),
            ("USD".to_owned(), 0.25),
        ]
    );
    assert!(costs.iter().all(|cost| cost.model == "default"));
    let reported: Vec<(String, String, Option<f64>)> = db
        .daily_usage()
        .unwrap()
        .into_iter()
        .map(|row: DailyUsage| (row.model, row.currency, row.reported_cost))
        .collect();
    assert_eq!(
        reported,
        [
            ("claude-opus-5-5".to_owned(), "USD".to_owned(), None),
            ("default".to_owned(), "USD".to_owned(), Some(1.5)),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_base_survives_a_new_runtime() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        turn(opened(), &[cost(0.5)], json!({})).exit(0),
        turn(
            Script::handshake()
                .expect("session/resume")
                .reply(json!({"configOptions": [model_option("default")]})),
            &[cost(0.8)],
            json!({}),
        ),
    ]);
    let env = env(&server, &fake).await;
    let thread = first_turn(&env).await;
    fake.gone(0).await;

    let reopened = env.reopen_with_agent(&server, &fake).await;
    next_turn(&reopened, thread).await;

    assert_eq!(
        amounts(&env.other_connection().agent_turn_costs(thread).unwrap()),
        [("USD".to_owned(), 0.5), ("USD".to_owned(), 0.3)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_without_usage_records_nothing_and_counts_as_a_gap() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[], json!({}));
    let script = turn(script, &[], meta(&[("claude-opus-5-5", 5, 0)]));
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;

    let thread = first_turn(&env).await;
    next_turn(&env.runtime, thread).await;

    let db = env.other_connection();
    assert_eq!(db.request_usage(thread).unwrap().len(), 1);
    assert!(db.agent_turn_costs(thread).unwrap().is_empty());
    assert_eq!(env.runtime.usage_gaps(1).await.unwrap().acp_turns, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_thread_takes_its_turn_costs_and_keeps_the_day() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([turn(
        opened(),
        &[cost(0.5)],
        meta(&[("claude-opus-5-5", 10, 0)]),
    )]);
    let env = env(&server, &fake).await;
    let thread = first_turn(&env).await;
    let before = env.other_connection().daily_usage().unwrap();

    env.runtime.delete_thread(thread).await.unwrap();

    let db = env.other_connection();
    assert!(db.agent_turn_costs(thread).unwrap().is_empty());
    assert!(db.request_usage(thread).unwrap().is_empty());
    assert_eq!(db.daily_usage().unwrap(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn clearing_the_usage_keeps_the_session_base() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[cost(0.5)], json!({}));
    let script = turn(script, &[cost(0.75)], json!({}));
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;
    let thread = first_turn(&env).await;

    env.runtime.clear_usage().await.unwrap();
    next_turn(&env.runtime, thread).await;

    assert_eq!(
        amounts(&env.other_connection().agent_turn_costs(thread).unwrap()),
        [("USD".to_owned(), 0.25)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_without_a_reported_cost_are_a_provisional_estimate_until_the_next_reported_cost() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[], meta(&[("claude-opus-5-5", 1_000_000, 0)]));
    let script = turn(
        script,
        &[cost(2.0)],
        meta(&[("claude-opus-5-5", 1_000_000, 0)]),
    );
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;
    // O preço pela chave `agente/modelo`, sem o sufixo `[...]` (J45).
    let settings = json!({ "models": { "claude-agent/claude-opus-5-5": { "pricing": {
        "input": 4, "output": 10,
    } } } });
    std::fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let thread = first_turn(&env).await;

    let estimated = env
        .runtime
        .usage_report(1, UsageGrouping::Model)
        .await
        .unwrap();
    next_turn(&env.runtime, thread).await;
    let reported = env
        .runtime
        .usage_report(1, UsageGrouping::Model)
        .await
        .unwrap();

    // Um milhão de tokens de entrada a 4 por milhão.
    let costs = |report: &UsageReport| -> Vec<(f64, Vec<CostQuality>)> {
        report
            .total
            .costs
            .iter()
            .map(|cost| (cost.amount, cost.qualities.iter().copied().collect()))
            .collect()
    };
    // Os tokens do agente são uma estimativa, sem o equivalente em API de uma assinatura, e o
    // override sem `since` marca o preço das settings.
    assert_eq!(
        costs(&estimated),
        [(4.0, vec![CostQuality::Estimate, CostQuality::SettingsPrice])]
    );
    // O acumulado de 2 que o agente informou no segundo turno já cobre o primeiro: ele substitui
    // a estimativa provisória, e o período soma o que o agente cobrou, sem contar duas vezes.
    assert_eq!(costs(&reported), [(2.0, vec![CostQuality::AgentReported])]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_never_reports_a_cost_keeps_the_estimate_of_each_turn() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[], meta(&[("claude-opus-5-5", 1_000_000, 0)]));
    let script = turn(script, &[], meta(&[("claude-opus-5-5", 500_000, 0)]));
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;
    let settings = json!({ "models": { "claude-agent/claude-opus-5-5": { "pricing": {
        "input": 4, "output": 10,
    } } } });
    std::fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let thread = first_turn(&env).await;
    next_turn(&env.runtime, thread).await;

    let report = env
        .runtime
        .usage_report(1, UsageGrouping::Model)
        .await
        .unwrap();

    // Um milhão e meio de tokens de entrada a 4 por milhão.
    let costs: Vec<f64> = report.total.costs.iter().map(|cost| cost.amount).collect();
    assert_eq!(costs, [6.0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_clear_the_turns_without_usage_count_again_from_zero() {
    let server = TestServer::start().await;
    let script = turn(opened(), &[], json!({}));
    let script = turn(script, &[], json!({}));
    let fake = FakeAgent::new([script]);
    let env = env(&server, &fake).await;
    let thread = first_turn(&env).await;
    assert_eq!(env.runtime.usage_gaps(1).await.unwrap().acp_turns, 1);

    env.clock.advance(60_000);
    env.runtime.clear_usage().await.unwrap();

    assert_eq!(
        env.runtime.usage_gaps(1).await.unwrap(),
        UsageGaps::default(),
        "o turno de antes do clear fica fora"
    );
    env.clock.advance(60_000);
    next_turn(&env.runtime, thread).await;
    assert_eq!(env.runtime.usage_gaps(1).await.unwrap().acp_turns, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cost_without_currency_is_dropped_and_the_turn_keeps_its_tokens() {
    let server = TestServer::start().await;
    let blank = json!({
        "sessionUpdate": "usage_update", "used": 10, "size": 100,
        "cost": {"amount": 1.5, "currency": ""},
    });
    let fake = FakeAgent::new([turn(
        opened(),
        &[blank],
        meta(&[("claude-opus-5-5", 1200, 80)]),
    )]);
    let env = env(&server, &fake).await;

    let thread = first_turn(&env).await;

    let db = env.other_connection();
    let usages: Vec<TokenUsage> = db
        .request_usage(thread)
        .unwrap()
        .into_iter()
        .map(|record| record.usage)
        .collect();
    assert_eq!(usages, [tokens(1200, 80, 0, 0)]);
    assert_eq!(db.agent_turn_costs(thread).unwrap(), []);
}
