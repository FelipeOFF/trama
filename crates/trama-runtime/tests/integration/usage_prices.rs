//! A busca do preço, a faixa de cada request e a poda pela API do runtime (J21, J22, J42, J45):
//! o override exato, o do modelo do vendor e o preço embutido vigente no dia, a faixa
//! `long_context` decidida na gravação, que um limiar criado depois não muda, e a retenção.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
// Os preços são literais exatos.
#![allow(clippy::float_cmp)]

use crate::common;

use std::fs;

use common::anthropic::{cache_usage, message_end, message_start_with, text_block};
use common::{Env, Reply, START, TestServer, finish};
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use trama_core::{PricingTier, Purpose, TokenUsage};
use trama_db::RequestUsage;
use trama_runtime::{PriceOrigin, PriceRates};

fn configure(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// Uma resposta da Anthropic com a entrada, a leitura e a gravação de 5 min do cache.
fn answer(input: u64, read: u64, write: u64) -> Reply {
    Reply::sse(
        message_start_with("msg_1", cache_usage(input, read, write, Some((write, 0))))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 5),
    )
}

/// Roda um turno e devolve a faixa de cada request gravado nele.
async fn tiers_of_a_turn(env: &Env, prompt: &str) -> Vec<PricingTier> {
    let (_, outcome) = finish(env.start(prompt).await).await;
    env.other_connection()
        .request_usage(outcome.turn.thread_id)
        .unwrap()
        .into_iter()
        .map(|record| record.pricing_tier)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_price_is_the_exact_override_then_the_vendor_override_then_the_builtin_of_the_day() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    configure(
        &env,
        &json!({ "models": {
            "openrouter/anthropic/claude-opus-5.5": { "pricing": { "input": 1, "output": 2 } },
            "anthropic/claude-opus-5-5": {
                "pricing": { "input": 3, "output": 9, "currency": "EUR", "since": "2026-12-01" },
            },
        } }),
    );
    let input = |access, model, day| {
        env.runtime
            .price(access, model, day)
            .unwrap()
            .map(|price| (price.standard.input, price.currency))
    };

    // O override exato vence o do vendor, inclusive antes do `since` dele.
    assert_eq!(
        input("openrouter", "anthropic/claude-opus-5.5", "2026-11-25"),
        Some((1.0, "USD".to_owned()))
    );
    // O Copilot cai no override do modelo do vendor a partir do `since`.
    assert_eq!(
        input("copilot", "claude-opus-5.5", "2026-12-01"),
        Some((3.0, "EUR".to_owned()))
    );
    assert_eq!(
        input("anthropic", "claude-opus-5-5[effort=high]", "2026-12-05"),
        Some((3.0, "EUR".to_owned()))
    );
    // Antes do `since`, vale o preço embutido do dia.
    let builtin = env
        .runtime
        .price("anthropic", "claude-opus-5-5", "2026-11-30")
        .unwrap()
        .unwrap();
    assert_eq!(builtin.standard.input, 4.0);
    assert!(
        matches!(builtin.origin, PriceOrigin::Builtin { source, .. } if source.starts_with("https://"))
    );
    assert!(!builtin.rewrites_history());
    // Antes da primeira vigência embutida, e sem override, não há preço.
    assert_eq!(input("anthropic", "claude-opus-5-5", "2025-01-01"), None);
    assert_eq!(input("anthropic", "modelo-sem-preco", "2026-12-05"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_override_without_the_cache_prices_takes_them_from_the_input() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    configure(
        &env,
        &json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": {
            "input": 2,
            "output": 8,
            "fast": { "input": 4, "output": 16, "cache_read": 1 },
        } } } }),
    );

    let price = env
        .runtime
        .price("anthropic", "claude-opus-5-5", "2020-01-01")
        .unwrap()
        .unwrap();

    assert_eq!(
        price.standard,
        PriceRates {
            input: 2.0,
            output: 8.0,
            cache_read: 0.2,
            cache_write_5m: 2.5,
            cache_write_1h: 4.0,
        }
    );
    assert_eq!(
        price.fast,
        Some(PriceRates {
            input: 4.0,
            output: 16.0,
            cache_read: 1.0,
            cache_write_5m: 5.0,
            cache_write_1h: 8.0,
        })
    );
    assert_eq!(price.long_context, None);
    assert_eq!(price.currency, "USD");
    // Sem `since`, o override vale para todo o histórico.
    assert!(price.rewrites_history());
    assert_eq!(
        price.origin,
        PriceOrigin::Settings {
            id: "anthropic/claude-opus-5-5".to_owned(),
            since: None
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_whose_whole_input_passes_the_threshold_records_the_long_context_tier() {
    let server = TestServer::start().await;
    // 600 de entrada, 300 lidos e 200 gravados passam dos 1000; 500, 300 e 200 não passam.
    server.reply(answer(600, 300, 200));
    server.reply(answer(500, 300, 200));
    let env = Env::new(&server).await;
    configure(
        &env,
        &json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": {
            "input": 4, "output": 20, "long_context_threshold": 1000,
        } } } }),
    );

    assert_eq!(
        tiers_of_a_turn(&env, "Oi").await,
        [PricingTier::LongContext]
    );
    assert_eq!(
        tiers_of_a_turn(&env, "Oi de novo").await,
        [PricingTier::Standard]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_threshold_created_later_keeps_the_tier_of_the_recorded_requests() {
    let server = TestServer::start().await;
    server.reply(answer(600, 300, 200));
    server.reply(answer(600, 300, 200));
    let env = Env::new(&server).await;

    let first = finish(env.start("Oi").await).await.1.turn.thread_id;
    configure(
        &env,
        &json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": {
            "input": 4, "output": 20, "long_context_threshold": 1000,
        } } } }),
    );
    let later = tiers_of_a_turn(&env, "Oi de novo").await;

    // O primeiro request continua `standard`; só o gravado depois do limiar é `long_context`.
    let recorded = env.other_connection().request_usage(first).unwrap();
    assert_eq!(recorded[0].pricing_tier, PricingTier::Standard);
    assert_eq!(later, [PricingTier::LongContext]);
    let daily = env.other_connection().daily_usage().unwrap();
    let mut kept: Vec<_> = daily
        .iter()
        .map(|row| (row.pricing_tier, row.request_count))
        .collect();
    kept.sort_by_key(|(tier, _)| tier.as_str());
    assert_eq!(
        kept,
        [(PricingTier::LongContext, 1), (PricingTier::Standard, 1)]
    );
}

const DAY: i64 = 86_400_000;

/// Os dias da tabela diária, sem repetição.
fn days(env: &Env) -> Vec<String> {
    let mut days: Vec<String> = env
        .other_connection()
        .daily_usage()
        .unwrap()
        .into_iter()
        .map(|row| row.local_day)
        .collect();
    days.dedup();
    days
}

/// Um request antigo, gravado direto no banco, sem thread.
fn old_request(day: &str) -> RequestUsage {
    RequestUsage {
        thread: None,
        round: None,
        attempt: 0,
        purpose: Purpose::Title,
        access_provider: "anthropic".to_owned(),
        metered_api: false,
        model_provider: "anthropic".to_owned(),
        model: "claude-haiku-5-5".to_owned(),
        usage: TokenUsage::default(),
        pricing_tier: PricingTier::Standard,
        requested_ttl: None,
        requested_at: START,
        local_day: day.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_positive_retention_prunes_the_old_days_at_most_once_a_day_when_recording() {
    let server = TestServer::start().await;
    server.always("POST", "/v1/messages", answer(10, 0, 0));
    let env = Env::with(&server, |options| options.with_time_zone(TimeZone::UTC)).await;

    // Sem retenção, nada sai.
    let first = finish(env.start("dia 16").await).await.1.turn.thread_id;
    env.clock.advance(DAY);
    finish(env.start("dia 17").await).await;
    env.clock.advance(DAY);
    finish(env.start("dia 18").await).await;
    assert_eq!(days(&env), ["2025-11-16", "2025-11-17", "2025-11-18"]);
    assert_eq!(
        env.other_connection().usage_state().unwrap().last_prune_day,
        None
    );

    // Com 2 dias, a próxima gravação guarda só ontem e hoje.
    configure(&env, &json!({ "usage": { "retention_days": 2 } }));
    finish(env.start("dia 18 de novo").await).await;
    assert_eq!(days(&env), ["2025-11-17", "2025-11-18"]);
    assert_eq!(env.other_connection().request_usage(first).unwrap(), []);
    assert_eq!(
        env.other_connection()
            .usage_state()
            .unwrap()
            .last_prune_day
            .as_deref(),
        Some("2025-11-18")
    );

    // No mesmo dia, a poda não roda de novo.
    env.other_connection()
        .record_requests(&[old_request("2025-11-10")])
        .unwrap();
    finish(env.start("dia 18, terceira").await).await;
    assert_eq!(days(&env), ["2025-11-10", "2025-11-17", "2025-11-18"]);

    // No dia seguinte, sim.
    env.clock.advance(DAY);
    finish(env.start("dia 19").await).await;
    assert_eq!(days(&env), ["2025-11-18", "2025-11-19"]);
}
