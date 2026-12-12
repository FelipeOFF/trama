//! O `trama usage` de ponta a ponta (J22, J23, J44, J45): a tabela preenchida pelo `trama run`
//! contra o servidor local, o fuso fixo pelo `TZ`, os agrupamentos, o texto e o `--json`, o custo
//! com a qualidade e o `trama usage clear`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::anthropic::{cache_usage, message_end, message_start, message_start_with, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::{CacheWriteSplit, PricingTier, Purpose, Timestamp, TokenUsage};
use trama_db::RequestUsage;

/// O fuso de todos os processos dos testes.
const ZONE: &str = "UTC";

/// O instante de agora, em milissegundos.
fn now() -> Timestamp {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    Timestamp::from_millis(i64::try_from(elapsed.as_millis()).unwrap())
}

/// O dia local de hoje no fuso dos testes e o de `back` dias antes.
fn day(back: i64) -> String {
    jiff::Zoned::now()
        .with_time_zone(jiff::tz::TimeZone::UTC)
        .date()
        .checked_sub(jiff::Span::new().days(back))
        .unwrap()
        .to_string()
}

fn answer(input: u64, output: u64) -> Reply {
    Reply::sse(
        message_start("msg_1", input) + &text_block(0, &["Oi"]) + &message_end("end_turn", output),
    )
}

fn settings(cli: &Cli, settings: &Value) {
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(cli.instance().join("settings.json"), settings.to_string()).unwrap();
}

/// O preço de `anthropic/claude-opus-5-5` nas settings da instância.
fn price(cli: &Cli, pricing: &Value) {
    settings(
        cli,
        &json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": pricing } } }),
    );
}

async fn run(cli: &Cli, server: &TestServer, prompt: &str) {
    let run = output(cli.trama(server).env("TZ", ZONE).args(["run", prompt])).await;
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
}

/// O `trama usage` com os argumentos, que precisa sair com 0, e o stdout dele.
async fn usage(cli: &Cli, server: &TestServer, args: &[&str]) -> String {
    let shown = output(cli.trama(server).env("TZ", ZONE).arg("usage").args(args)).await;
    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    stdout(&shown)
}

/// O cabeçalho do texto num registro que começou hoje: o período de 30 dias fica incompleto.
fn header(days: i64) -> String {
    let today = day(0);
    let unit = if days == 1 { "dia" } else { "dias" };
    let mut header = format!(
        "registrado desde {today}\nperíodo: {} a {today}, {days} {unit}",
        day(days - 1),
    );
    if days > 1 {
        header = header + ", incompleto: começa antes de " + &today;
    }
    header.push('\n');
    header
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_table_shows_only_since_when_it_records() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    assert_eq!(
        usage(&cli, &server, &[]).await,
        format!("registrado desde {}\n", day(0))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_usage_of_a_run_shows_by_model_with_the_cost_of_the_settings_price() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    let cli = Cli::new();
    // 1000 de entrada a 2 e 100 de saída a 10 por milhão: 0,003.
    price(&cli, &json!({ "input": 2, "output": 10 }));
    run(&cli, &server, "Oi").await;

    let shown = usage(&cli, &server, &[]).await;

    assert_eq!(
        shown,
        header(30)
            + "anthropic/claude-opus-5-5: 1 request, entrada 1000, saída 100, cache lido 0, \
               cache gravado 0, custo 0.003000 USD (preço das settings)\n\
               total: 1 request, entrada 1000, saída 100, cache lido 0, cache gravado 0, \
               custo 0.003000 USD (preço das settings)\n\
               0 requests com a faixa aproximada\n\
               0 requests sem preço\n"
    );
    // Num dia só, o período começa no registro e fica completo.
    assert!(
        usage(&cli, &server, &["--days", "1"])
            .await
            .starts_with(&header(1)),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_json_has_both_parcels_the_cost_with_its_quality_and_the_period() {
    let server = TestServer::start().await;
    // 100 de entrada, 30 lidos e 50 gravados (20 de 5 min e 30 de 1 h), com 5 de saída.
    server.reply(Reply::sse(
        message_start_with("msg_1", cache_usage(100, 30, 50, Some((20, 30))))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 5),
    ));
    let cli = Cli::new();
    price(
        &cli,
        &json!({ "input": 1, "output": 1, "cache_read": 1, "cache_write_5m": 1, "cache_write_1h": 1, "since": "2020-01-01" }),
    );
    run(&cli, &server, "Oi").await;

    let mut shown: Value = serde_json::from_str(&usage(&cli, &server, &["--json"]).await).unwrap();

    let tracking_since = shown["tracking_since"].take();
    let now = now().as_millis();
    assert!(
        tracking_since.as_i64().is_some_and(|since| since <= now),
        "{tracking_since}"
    );
    let totals = json!({
        "requests": 1,
        "input_tokens": 100,
        "output_tokens": 5,
        "cache_read_tokens": 30,
        "cache_write_tokens": 50,
        "cache_write_5m_tokens": 20,
        "cache_write_1h_tokens": 30,
        // 185 tokens a 1 por milhão; com `since`, o override é um preço calculado.
        "cost": [{ "currency": "USD", "amount": 0.000_185, "quality": ["calculated"] }],
        "unpriced_requests": 0,
        "approximate_tier_requests": 0,
    });
    let mut group = totals.clone();
    group["key"] = json!("anthropic/claude-opus-5-5");
    assert_eq!(
        shown,
        json!({
            "by": "model",
            "period": { "days": 30, "first_day": day(29), "last_day": day(0), "incomplete": true },
            "tracking_since": null,
            "recorded_since": day(0),
            "groups": [group],
            "total": totals,
            "approximate_tier_requests": 0,
            "unpriced_requests": 0,
            "jev_compactions_without_usage": 0,
            "acp_turns_without_usage": 0,
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_grouping_shows_its_key_and_the_provider_shows_the_model_provider_beside_it() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    let title = json!({ "title": "Oi", "summary": "Um oi.", "keywords": ["oi"], "intents": ["cumprimentar"] });
    server.side_reply(Reply::sse(
        message_start("msg_t", 500)
            + &text_block(0, &[&title.to_string()])
            + &message_end("end_turn", 10),
    ));
    let cli = Cli::new();
    run(&cli, &server, "Oi").await;
    let keys = |shown: &str| -> Vec<String> {
        shown
            .lines()
            .skip(2)
            .take_while(|line| !line.starts_with("total:"))
            .map(|line| line.split_once(':').unwrap().0.to_owned())
            .collect()
    };

    let by_purpose = usage(&cli, &server, &["--by", "purpose"]).await;
    let by_day = usage(&cli, &server, &["--by", "day"]).await;
    let by_provider = usage(&cli, &server, &["--by", "provider"]).await;
    let by_provider_json: Value =
        serde_json::from_str(&usage(&cli, &server, &["--by", "provider", "--json"]).await).unwrap();

    assert_eq!(keys(&by_purpose), ["conversation", "title"]);
    assert_eq!(keys(&by_day), [day(0)]);
    assert!(
        by_day.contains(&format!("{}: 2 requests, entrada 1500, saída 110,", day(0))),
        "{by_day}"
    );
    assert_eq!(keys(&by_provider), ["anthropic (anthropic)"]);
    assert_eq!(by_provider_json["by"], "provider");
    assert_eq!(by_provider_json["groups"][0]["key"], "anthropic");
    assert_eq!(
        by_provider_json["groups"][0]["model_providers"],
        json!(["anthropic"])
    );
    assert_eq!(by_provider_json["groups"][0]["requests"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_without_a_price_shows_unpriced_out_of_the_sum() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    server.reply(answer(1000, 100));
    let cli = Cli::new();
    price(&cli, &json!({ "input": 1, "output": 10 }));
    run(&cli, &server, "Oi").await;
    // Um modelo que nem as settings nem os preços embutidos conhecem.
    let catalog = common::anthropic::listing(vec![
        common::anthropic::listed("claude-opus-5-5", 32_000),
        common::anthropic::listed("claude-sem-preco", 32_000),
    ]);
    let mut command = cli.trama(&server);
    // Depois do `trama`, que põe o catálogo padrão.
    server.always("GET", "/v1/models", catalog);
    let other = output(command.env("TZ", ZONE).args([
        "run",
        "--model",
        "anthropic/claude-sem-preco",
        "Oi",
    ]))
    .await;
    assert_eq!(other.status.code(), Some(0), "{}", stderr(&other));

    let shown = usage(&cli, &server, &[]).await;

    assert!(
        shown.contains(
            "anthropic/claude-sem-preco: 1 request, entrada 1000, saída 100, cache lido 0, \
             cache gravado 0, custo sem preço\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains(
            "total: 2 requests, entrada 2000, saída 200, cache lido 0, cache gravado 0, \
                        custo 0.002000 USD (preço das settings) + 1 request sem preço\n"
        ),
        "{shown}"
    );
    assert!(
        shown.ends_with("0 requests com a faixa aproximada\n1 request sem preço\n"),
        "{shown}"
    );
    let json: Value = serde_json::from_str(&usage(&cli, &server, &["--json"]).await).unwrap();
    assert_eq!(json["unpriced_requests"], 1);
    assert_eq!(json["groups"][1]["cost"], json!([]));
}

/// Um request de hoje gravado direto no banco, de um provider que o servidor local não faz.
fn inserted(access: &str, tier: PricingTier) -> RequestUsage {
    RequestUsage {
        thread: None,
        round: None,
        attempt: 0,
        purpose: Purpose::Conversation,
        access_provider: access.to_owned(),
        metered_api: false,
        model_provider: "anthropic".to_owned(),
        model: "claude-opus-5.5".to_owned(),
        usage: TokenUsage {
            input: 1_000_000,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write_split: Some(CacheWriteSplit::default()),
        },
        pricing_tier: tier,
        requested_ttl: None,
        requested_at: now(),
        local_day: day(0),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_shows_the_api_equivalent_and_a_tier_without_price_counts_as_approximate() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    let cli = Cli::new();
    run(&cli, &server, "Oi").await;
    price(&cli, &json!({ "input": 2, "output": 10 }));
    // O Copilot pede o login da assinatura; a linha dele entra direto no banco.
    cli.db()
        .record_requests(&[
            inserted("copilot", PricingTier::Standard),
            inserted("anthropic", PricingTier::Fast),
        ])
        .unwrap();

    let shown = usage(&cli, &server, &["--by", "provider"]).await;

    assert!(
        shown.contains(
            "copilot (anthropic): 1 request, entrada 1000000, saída 0, cache lido 0, \
             cache gravado 0, custo 2.000000 USD (equivalente em API; estimativa; preço das \
             settings)\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains("1 request com a faixa aproximada\n"),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_builtin_price_shows_a_calculated_cost() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    let cli = Cli::new();
    run(&cli, &server, "Oi").await;

    let shown = usage(&cli, &server, &[]).await;

    assert!(shown.contains(" USD (calculado)\n"), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_empties_the_table_and_restarts_since_when_it_records() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    let cli = Cli::new();
    run(&cli, &server, "Oi").await;
    let before = cli.db().usage_state().unwrap().tracking_since;

    let cleared = usage(&cli, &server, &["clear"]).await;

    assert_eq!(
        cleared,
        format!("uso apagado; registrado desde {}\n", day(0))
    );
    assert_eq!(cli.db().daily_usage().unwrap(), []);
    assert!(cli.db().usage_state().unwrap().tracking_since > before);
    assert_eq!(
        usage(&cli, &server, &[]).await,
        format!("registrado desde {}\n", day(0))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_days_that_is_not_a_positive_integer_or_an_unknown_by_exits_with_two() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    for args in [
        ["--days", "0"],
        ["--days", "-3"],
        ["--days", "dez"],
        ["--by", "turno"],
    ] {
        let shown = output(cli.trama(&server).arg("usage").args(args)).await;
        assert_eq!(shown.status.code(), Some(2), "{args:?}: {}", stderr(&shown));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_help_lists_usage_and_describes_its_options_and_clear() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    let help = output(cli.trama(&server).arg("--help")).await;
    let usage_help = output(cli.trama(&server).args(["usage", "--help"])).await;

    assert!(stdout(&help).contains("usage"), "{}", stdout(&help));
    let usage_help = stdout(&usage_help);
    for option in [
        "--days", "--by", "--json", "clear", "day", "model", "provider", "purpose",
    ] {
        assert!(usage_help.contains(option), "{option}: {usage_help}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_settings_check_points_the_price_and_the_usage_in_the_workspace_file() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    // O projeto aberto como workspace, como um `trama run` deixaria.
    fs::create_dir_all(cli.instance()).unwrap();
    cli.db().open_workspace(&cli.project()).unwrap();
    let workspace = cli.project().join(".trama");
    fs::create_dir_all(&workspace).unwrap();
    let file = json!({
        "models": { "anthropic/claude-opus-5-5": {
            "pricing": { "input": 1, "output": 2 },
            "prompt_cache": { "ttl": "5m" },
        } },
        "usage": { "retention_days": 7 },
    });
    fs::write(workspace.join("settings.json"), file.to_string()).unwrap();

    let check = output(cli.trama(&server).args(["settings", "check"])).await;

    let shown = format!("{}{}", stdout(&check), stderr(&check));
    assert_eq!(check.status.code(), Some(2), "{shown}");
    assert!(
        shown.contains("models.anthropic/claude-opus-5-5.pricing"),
        "{shown}"
    );
    assert!(shown.contains("usage"), "{shown}");
    assert!(!shown.contains("prompt_cache"), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_succeeds_even_with_instance_settings_that_do_not_parse() {
    let server = TestServer::start().await;
    server.reply(answer(1000, 100));
    let cli = Cli::new();
    run(&cli, &server, "Oi").await;
    std::fs::write(cli.instance().join("settings.json"), "{ quebrado").unwrap();

    let cleared = usage(&cli, &server, &["clear"]).await;

    assert_eq!(
        cleared,
        format!("uso apagado; registrado desde {}\n", day(0))
    );
    assert_eq!(cli.db().daily_usage().unwrap(), []);
}
