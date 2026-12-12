//! O custo calculado na leitura pela API do runtime (J22, J42, J45): cada linha pelo preço da
//! faixa dela, a faixa sem preço pelo `standard`, o modelo sem preço fora da soma e o equivalente
//! em API das assinaturas.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
// Os custos esperados são somas exatas de potências de dois e de inteiros.
#![allow(clippy::float_cmp)]

use crate::common;

use std::collections::BTreeSet;
use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, START, TestServer, finish};
use jiff::tz::TimeZone;
use serde_json::json;
use trama_core::{CacheWriteSplit, PricingTier, Purpose, TokenUsage};
use trama_db::RequestUsage;
use trama_runtime::{CostQuality, UsageGrouping};

fn request(access: &str, model: &str, tier: PricingTier, input: u64, output: u64) -> RequestUsage {
    RequestUsage {
        thread: None,
        round: None,
        attempt: 0,
        purpose: Purpose::Conversation,
        access_provider: access.to_owned(),
        metered_api: false,
        model_provider: "anthropic".to_owned(),
        model: model.to_owned(),
        usage: TokenUsage {
            input,
            output,
            cache_read: 0,
            cache_write: 0,
            cache_write_split: Some(CacheWriteSplit::default()),
        },
        pricing_tier: tier,
        requested_ttl: None,
        requested_at: START,
        local_day: "2025-11-16".to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_row_takes_the_price_of_its_tier_and_the_quality_of_its_price() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| options.with_time_zone(TimeZone::UTC)).await;
    let settings = json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": {
        "input": 1, "output": 10, "fast": { "input": 2, "output": 20 },
    } } } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let million = 1_000_000;
    env.other_connection()
        .record_requests(&[
            // 1 de entrada e 1 de saída.
            request(
                "anthropic",
                "claude-opus-5-5",
                PricingTier::Standard,
                million,
                million / 10,
            ),
            // A linha `fast`, que nenhum request de hoje grava, sai pelo preço `fast`: 2.
            request(
                "anthropic",
                "claude-opus-5-5",
                PricingTier::Fast,
                million,
                0,
            ),
            // Sem preço de contexto longo, sai pelo `standard`, aproximada: 1.
            request(
                "anthropic",
                "claude-opus-5-5",
                PricingTier::LongContext,
                million,
                0,
            ),
            // A assinatura do Copilot, pelo override do modelo do vendor: 1, estimativa.
            request(
                "copilot",
                "claude-opus-5.5",
                PricingTier::Standard,
                million,
                0,
            ),
            request(
                "anthropic",
                "modelo-sem-preco",
                PricingTier::Standard,
                million,
                0,
            ),
        ])
        .unwrap();

    let report = env
        .runtime
        .usage_report(30, UsageGrouping::Model)
        .await
        .unwrap();

    let keys: Vec<&str> = report
        .groups
        .iter()
        .map(|group| group.key.as_str())
        .collect();
    assert_eq!(
        keys,
        ["anthropic/claude-opus-5-5", "anthropic/modelo-sem-preco"]
    );
    let opus = &report.groups[0].totals;
    assert_eq!(opus.requests, 4);
    assert_eq!(opus.costs.len(), 1);
    assert_eq!(opus.costs[0].currency, "USD");
    assert_eq!(opus.costs[0].amount, 6.0);
    assert_eq!(
        opus.costs[0].qualities,
        BTreeSet::from([
            CostQuality::ApiEquivalent,
            CostQuality::Estimate,
            CostQuality::SettingsPrice
        ])
    );
    assert_eq!(opus.approximate_tier_requests, 1);
    assert_eq!(opus.unpriced_requests, 0);
    let unpriced = &report.groups[1].totals;
    assert_eq!(unpriced.costs, []);
    assert_eq!(unpriced.unpriced_requests, 1);
    assert_eq!(report.total.requests, 5);
    assert_eq!(report.total.costs[0].amount, 6.0);
    assert_eq!(report.total.unpriced_requests, 1);
    assert_eq!(report.total.approximate_tier_requests, 1);
    assert_eq!(report.total.usage.input, 5 * million);
    assert_providers(&env).await;
}

/// O custo por provider de acesso das linhas do teste anterior: os providers do modelo de cada um
/// e as qualidades, com o preço das settings também na assinatura (J45).
async fn assert_providers(env: &Env) {
    let by_provider = env
        .runtime
        .usage_report(30, UsageGrouping::Provider)
        .await
        .unwrap();
    let providers: Vec<(&str, &[String])> = by_provider
        .groups
        .iter()
        .map(|group| (group.key.as_str(), group.model_providers.as_slice()))
        .collect();
    assert_eq!(
        providers,
        [
            ("anthropic", ["anthropic".to_owned()].as_slice()),
            ("copilot", ["anthropic".to_owned()].as_slice()),
        ]
    );
    assert_eq!(
        by_provider.groups[0].totals.costs[0].qualities,
        BTreeSet::from([CostQuality::SettingsPrice])
    );
    assert_eq!(
        by_provider.groups[1].totals.costs[0].qualities,
        BTreeSet::from([
            CostQuality::ApiEquivalent,
            CostQuality::Estimate,
            CostQuality::SettingsPrice
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_an_override_changes_the_cost_of_the_past_days_it_covers_on_the_next_read() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| options.with_time_zone(TimeZone::UTC)).await;
    let price = |input: u32, since: Option<&str>| {
        let mut pricing = json!({ "input": input, "output": 1 });
        if let Some(since) = since {
            pricing["since"] = json!(since);
        }
        let settings = json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": pricing } } });
        fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    };
    env.other_connection()
        .record_requests(&[request(
            "anthropic",
            "claude-opus-5-5",
            PricingTier::Standard,
            1_000_000,
            0,
        )])
        .unwrap();
    let cost = || async {
        let report = env
            .runtime
            .usage_report(30, UsageGrouping::Day)
            .await
            .unwrap();
        report
            .total
            .costs
            .first()
            .map(|cost| (cost.amount, cost.qualities.clone()))
    };

    price(2, None);
    assert_eq!(
        cost().await,
        Some((2.0, BTreeSet::from([CostQuality::SettingsPrice])))
    );
    price(3, None);
    assert_eq!(
        cost().await,
        Some((3.0, BTreeSet::from([CostQuality::SettingsPrice])))
    );
    // Com `since`, o override vale a partir dele, e o custo sai calculado.
    price(4, Some("2025-11-16"));
    assert_eq!(
        cost().await,
        Some((4.0, BTreeSet::from([CostQuality::Calculated])))
    );
    // Um `since` depois do dia deixa o dia sem o override, e ali não há preço embutido.
    price(5, Some("2025-11-17"));
    assert_eq!(cost().await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_is_complete_since_the_latest_of_the_tracking_and_the_retention() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| options.with_time_zone(TimeZone::UTC)).await;
    // O registro começou em 2025-11-16; hoje é 2025-11-21.
    env.clock.advance(5 * 86_400_000);

    let report = env
        .runtime
        .usage_report(3, UsageGrouping::Day)
        .await
        .unwrap();
    assert_eq!(
        (report.first_day.as_str(), report.last_day.as_str()),
        ("2025-11-19", "2025-11-21")
    );
    assert_eq!(report.recorded_since, "2025-11-16");
    assert!(!report.incomplete);
    assert!(
        env.runtime
            .usage_report(7, UsageGrouping::Day)
            .await
            .unwrap()
            .incomplete
    );

    // Com 2 dias de retenção, o registro só está completo desde ontem.
    let settings = json!({ "usage": { "retention_days": 2 } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let report = env
        .runtime
        .usage_report(3, UsageGrouping::Day)
        .await
        .unwrap();
    assert_eq!(report.recorded_since, "2025-11-20");
    assert!(report.incomplete);
    assert_eq!(report.tracking_since, START);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_thread_view_is_complete_since_the_latest_of_the_tracking_and_the_retention() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| options.with_time_zone(TimeZone::UTC)).await;
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Oi"]) + &message_end("end_turn", 2),
    ));
    let handle = env.start("Oi").await;
    let thread = handle.thread();
    finish(handle).await;
    // O registro começou em 2025-11-16; hoje é 2025-11-21, com 2 dias de retenção.
    env.clock.advance(5 * 86_400_000);
    let settings = json!({ "usage": { "retention_days": 2 } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();

    let report = env
        .runtime
        .thread_usage_report(thread, Some(3))
        .await
        .unwrap();

    assert_eq!(report.first_day, "2025-11-19");
    assert_eq!(report.recorded_since, "2025-11-20");
    assert!(report.incomplete);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tokens_of_an_agent_outside_the_instance_settings_stay_an_estimate() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| options.with_time_zone(TimeZone::UTC)).await;
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Oi"]) + &message_end("end_turn", 2),
    ));
    let (_, outcome) = finish(env.start("Oi").await).await;
    let settings = json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": {
        "input": 1, "output": 1, "since": "2025-01-01",
    } } } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    // Um agente declarado só no workspace, ou que já saiu das settings, informou os tokens sem
    // custo.
    let tokens = RequestUsage {
        thread: Some(outcome.turn.thread_id),
        round: Some(trama_db::RequestRound {
            turn: outcome.turn.id,
            index: 0,
        }),
        access_provider: "meu-agente".to_owned(),
        ..request(
            "meu-agente",
            "claude-opus-5-5",
            PricingTier::Standard,
            1_000_000,
            0,
        )
    };
    env.other_connection()
        .record_agent_turn(&trama_db::AgentTurnUsage {
            thread: outcome.turn.thread_id,
            turn: outcome.turn.id,
            access_provider: "meu-agente".to_owned(),
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            session_id: "sess-1".to_owned(),
            requests: vec![tokens],
            cost: None,
            requested_at: START,
            local_day: "2025-11-16".to_owned(),
        })
        .unwrap();

    let report = env
        .runtime
        .usage_report(1, UsageGrouping::Provider)
        .await
        .unwrap();

    let agent = report
        .groups
        .iter()
        .find(|group| group.key == "meu-agente")
        .unwrap();
    assert_eq!(
        agent.totals.costs[0].qualities,
        BTreeSet::from([CostQuality::Estimate])
    );
}
