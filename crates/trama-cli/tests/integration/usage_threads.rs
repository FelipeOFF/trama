//! O uso por thread e o de uma thread no `trama usage` de ponta a ponta (J25, J43): o agente ACP
//! falso pelo lançador do `XProtect`, o servidor local da Anthropic, `TRAMA_HOME` e HOME
//! temporários e o fuso fixo pelo `TZ`. Também as linhas dos turnos ACP e das compactações pelo
//! Jev sem uso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
// Os custos esperados são somas exatas.
#![allow(clippy::float_cmp)]

use crate::common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::agent::{ClaudeAgent, idle, turn_start, update};
use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::{
    CacheWriteSplit, CompactionContent, ContentBlock, ModelRef, PricingTier, Purpose, ThreadId,
    Timestamp, TokenUsage, TurnState,
};
use trama_db::RequestUsage;

/// O fuso de todos os processos dos testes.
const ZONE: &str = "UTC";

/// O dia local de hoje no fuso dos testes e o de `back` dias antes.
fn day(back: i64) -> String {
    jiff::Zoned::now()
        .with_time_zone(jiff::tz::TimeZone::UTC)
        .date()
        .checked_sub(jiff::Span::new().days(back))
        .unwrap()
        .to_string()
}

fn now() -> Timestamp {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    Timestamp::from_millis(i64::try_from(elapsed.as_millis()).unwrap())
}

/// Um turno do Claude Agent que informa um custo acumulado e os tokens do `claude-opus-5-5` no
/// `_meta` do `idle`.
fn reported_turn(cost: f64, input: u64, output: u64) -> Vec<Value> {
    let mut steps = turn_start();
    steps.push(update(json!({
        "sessionUpdate": "usage_update", "used": 10, "size": 100,
        "cost": {"amount": cost, "currency": "USD"},
    })));
    steps.push(update(json!({
        "sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn",
        "_meta": {"quota": {"model_usage": [{
            "model": "claude-opus-5-5[1m]",
            "token_count": {"inputTokens": input, "outputTokens": output},
        }]}},
    })));
    steps
}

/// Roda um `trama run --json` no Claude Agent e devolve a thread.
async fn run_agent(cli: &Cli, agent: &ClaudeAgent) -> ThreadId {
    cli.claude_agent_on();
    let run = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", agent.executable())
            .env("TZ", ZONE)
            .args(["run", "--json", "--model", "claude-agent/default", "Oi"]),
    )
    .await;
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    thread_of(&stdout(&run))
}

/// Roda um `trama run --json` na Anthropic e devolve a thread.
async fn run_provider(cli: &Cli, server: &TestServer) -> ThreadId {
    server.reply(Reply::sse(
        message_start("msg_1", 1000) + &text_block(0, &["Oi"]) + &message_end("end_turn", 100),
    ));
    let run = output(
        cli.trama(server)
            .env("TZ", ZONE)
            .args(["run", "--json", "Oi"]),
    )
    .await;
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    thread_of(&stdout(&run))
}

fn thread_of(json: &str) -> ThreadId {
    let result: Value = serde_json::from_str(json).unwrap();
    result["thread"].as_str().unwrap().parse().unwrap()
}

/// O `trama usage` com os argumentos, que precisa sair com 0, e o stdout dele.
async fn usage(cli: &Cli, server: &TestServer, args: &[&str]) -> String {
    let shown = output(cli.trama(server).env("TZ", ZONE).arg("usage").args(args)).await;
    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    stdout(&shown)
}

async fn usage_json(cli: &Cli, server: &TestServer, args: &[&str]) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    serde_json::from_str(&usage(cli, server, &args).await).unwrap()
}

/// O preço de `anthropic/claude-opus-5-5` nas settings da instância, sem `since`: vale para todo o
/// histórico.
fn price_of(cli: &Cli, input: u64, output: u64) {
    fs::create_dir_all(cli.instance()).unwrap();
    let settings = json!({ "models": { "anthropic/claude-opus-5-5": { "pricing": {
        "input": input, "output": output,
    } } } });
    fs::write(cli.instance().join("settings.json"), settings.to_string()).unwrap();
}

/// 2 a entrada e 10 a saída.
fn price(cli: &Cli) {
    price_of(cli, 2, 10);
}

/// O cabeçalho do texto num registro que começou hoje, com o período de 30 dias incompleto.
fn header() -> String {
    let today = day(0);
    format!(
        "registrado desde {today}\nperíodo: {} a {today}, 30 dias, incompleto: começa antes de \
         {today}\n",
        day(29)
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn by_thread_lists_each_thread_with_the_agent_cost_and_a_deleted_one_leaves_the_day() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    price(&cli);
    let agent = ClaudeAgent::new(&json!([reported_turn(0.5, 1200, 80)]));
    let acp = run_agent(&cli, &agent).await;
    let provider = run_provider(&cli, &server).await;

    let shown = usage(&cli, &server, &["--by", "thread"]).await;

    let acp_line = format!(
        "{acp}: 1 request, entrada 1200, saída 80, cache lido 0, cache gravado 0, custo 0.500000 \
         USD (informado pelo agente)\n"
    );
    let provider_line = format!(
        "{provider}: 1 request, entrada 1000, saída 100, cache lido 0, cache gravado 0, custo \
         0.003000 USD (preço das settings)\n"
    );
    let mut lines = [acp_line, provider_line.clone()];
    lines.sort();
    let total = "total: 2 requests, entrada 2200, saída 180, cache lido 0, cache gravado 0, custo \
                 0.503000 USD (preço das settings; informado pelo agente)\n\
                 0 requests com a faixa aproximada\n\
                 0 requests sem preço\n";
    assert_eq!(shown, header() + &lines.concat() + total);

    cli.db().delete_thread(acp).unwrap();

    assert_eq!(
        usage(&cli, &server, &["--by", "thread"]).await,
        header() + &provider_line + total
    );
}

/// Um pedido auxiliar da thread de `back` dias atrás, gravado direto no banco: o título, com um
/// milhão de tokens de entrada no `claude-opus-5-5`.
fn old_title(thread: ThreadId, back: i64) -> RequestUsage {
    RequestUsage {
        thread: Some(thread),
        round: None,
        attempt: 0,
        purpose: Purpose::Title,
        access_provider: "anthropic".to_owned(),
        metered_api: false,
        model_provider: "anthropic".to_owned(),
        model: "claude-opus-5-5".to_owned(),
        usage: TokenUsage {
            input: 1_000_000,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write_split: Some(CacheWriteSplit::default()),
        },
        pricing_tier: PricingTier::Standard,
        requested_ttl: None,
        requested_at: now(),
        local_day: day(back),
    }
}

fn totals(requests: u64, input: u64, output: u64, cost: &Value) -> Value {
    json!({
        "requests": requests,
        "input_tokens": input,
        "output_tokens": output,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0,
        "cache_write_5m_tokens": 0,
        "cache_write_1h_tokens": 0,
        "cost": cost,
        "unpriced_requests": 0,
        "approximate_tier_requests": 0,
    })
}

fn group(key: &str, model: &str, purpose: &str, totals: Value) -> Value {
    let mut group = totals;
    group["key"] = json!(key);
    group["model"] = json!(model);
    group["purpose"] = json!(purpose);
    group
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_opens_by_model_and_purpose_since_its_first_record_or_in_the_period() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&json!([reported_turn(0.5, 1200, 80)]));
    let thread = run_agent(&cli, &agent).await;
    cli.db().record_requests(&[old_title(thread, 3)]).unwrap();
    // 4 por milhão de entrada, para todo o histórico.
    price_of(&cli, 4, 10);
    let id = thread.to_string();

    let mut shown = usage_json(&cli, &server, &["--thread", &id]).await;

    assert!(shown["tracking_since"].take().is_i64());
    let agent_cost = |amount: f64| json!([{ "currency": "USD", "amount": amount, "quality": ["agent_reported"] }]);
    let conversation = group(
        "anthropic/claude-opus-5-5 (conversation)",
        "anthropic/claude-opus-5-5",
        "conversation",
        totals(1, 1200, 80, &agent_cost(0.0)),
    );
    let title = group(
        "anthropic/claude-opus-5-5 (title)",
        "anthropic/claude-opus-5-5",
        "title",
        totals(
            1,
            1_000_000,
            0,
            &json!([{ "currency": "USD", "amount": 4.0, "quality": ["settings_price"] }]),
        ),
    );
    let reported = group(
        "claude-agent/default (conversation)",
        "claude-agent/default",
        "conversation",
        totals(0, 0, 0, &agent_cost(0.5)),
    );
    assert_eq!(
        shown,
        json!({
            "by": "model_purpose",
            "thread_id": id,
            "period": { "days": 4, "first_day": day(3), "last_day": day(0), "incomplete": true },
            "tracking_since": null,
            "recorded_since": day(0),
            "groups": [conversation, title, reported.clone()],
            "total": totals(2, 1_001_200, 80, &json!([{
                "currency": "USD", "amount": 4.5, "quality": ["settings_price", "agent_reported"],
            }])),
            "approximate_tier_requests": 0,
            "unpriced_requests": 0,
            "jev_compactions_without_usage": 0,
            "acp_turns_without_usage": 0,
        })
    );

    let period = usage_json(&cli, &server, &["--thread", &id, "--days", "1"]).await;
    assert_eq!(period["period"]["days"], 1);
    assert_eq!(
        period["groups"].as_array().unwrap().len(),
        2,
        "o título de 3 dias atrás fica fora: {period}"
    );
    let text = usage(&cli, &server, &["--thread", &id]).await;
    assert!(
        text.starts_with(&format!("thread {id}\nregistrado desde {}\n", day(0))),
        "{text}"
    );
    assert!(
        text.contains(
            "claude-agent/default (conversation): 0 requests, entrada 0, saída 0, cache lido 0, \
             cache gravado 0, custo 0.500000 USD (informado pelo agente)\n"
        ),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_by_thread_json_brings_the_thread_id_and_the_agent_label() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&json!([reported_turn(0.25, 10, 2)]));
    let thread = run_agent(&cli, &agent).await;

    let shown = usage_json(&cli, &server, &["--by", "thread"]).await;

    assert_eq!(shown["by"], "thread");
    let mut expected = totals(
        1,
        10,
        2,
        &json!([{ "currency": "USD", "amount": 0.25, "quality": ["agent_reported"] }]),
    );
    expected["key"] = json!(thread.to_string());
    expected["thread_id"] = json!(thread.to_string());
    assert_eq!(shown["groups"], json!([expected]));
    assert_eq!(shown["total"]["cost"], expected["cost"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_thread_fails_like_thread_show() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let thread = ThreadId::new().to_string();

    let shown = output(cli.trama(&server).args(["usage", "--thread", &thread])).await;
    let show = output(cli.trama(&server).args(["thread", "show", &thread])).await;

    assert_eq!(shown.status.code(), Some(1));
    assert_eq!(show.status.code(), Some(1));
    assert_eq!(stderr(&shown), stderr(&show));
}

/// Grava direto no banco uma compactação pelo Jev que voltou sem uso, num turno aberto de uma
/// thread nova do projeto.
fn jev_without_usage(cli: &Cli) {
    let mut db = cli.db();
    let opened = db.open_workspace(&cli.project()).unwrap();
    let thread = db.create_thread(opened.checkout.id, Some("Jev")).unwrap();
    let text = vec![ContentBlock::Text {
        text: "Oi".to_owned(),
    }];
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let (turn, _) = db
        .submit_prompt(thread.id, text, model, thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(thread.id).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let prompt = db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = db.thread(thread.id).unwrap().mutation_version;
    let jev = CompactionContent::Jev {
        removed: Vec::new(),
        truncated: Vec::new(),
    };
    db.record_compaction_without_usage(turn.id, prompt, jev, version)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_acp_turns_and_the_jev_compactions_without_usage_show_side_by_side() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let mut silent = turn_start();
    silent.push(idle("end_turn"));
    let agent = ClaudeAgent::new(&json!([silent]));
    run_agent(&cli, &agent).await;
    jev_without_usage(&cli);

    let text = usage(&cli, &server, &[]).await;
    let shown = usage_json(&cli, &server, &[]).await;

    assert_eq!(
        text,
        format!(
            "registrado desde {}\n1 turno ACP sem uso\n1 compactação pelo Jev sem uso\n",
            day(0)
        )
    );
    assert_eq!(shown["acp_turns_without_usage"], 1);
    assert_eq!(shown["jev_compactions_without_usage"], 1);
}
