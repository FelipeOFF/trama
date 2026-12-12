//! A detecção de quebra do cache do prompt pela API do runtime (J15, J36, J42): cada request de
//! conversa guarda a impressão no registro, e o que não lê nada do cache é comparado com o
//! anterior do mesmo modelo, com o evento no transcript e o aviso só na quebra certa.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{
    block_start, cache_usage, delta, listed, listing, message_end, message_start,
    message_start_with, text_block,
};
use common::{Ending, Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use trama_core::external::SessionId;
use trama_core::{
    CacheBaseline, CacheBaselineKind, CacheEvent, CacheEventKind, CacheParameter, CacheReason,
    CacheRelationship, CacheTtl, ContentBlock, MessageChange, PricingTier, Purpose, ThreadId,
    TokenUsage,
};
use trama_db::{CacheStamp, RequestUsage};
use trama_runtime::{Prompt, TurnEvent};

const MINUTE: i64 = 60 * 1_000;

/// Uma resposta da Anthropic com a entrada, a leitura e a gravação de cache.
fn cached(read: u64, write: u64) -> Reply {
    Reply::sse(
        message_start_with("msg_1", cache_usage(10, read, write, None))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 1),
    )
}

/// Uma resposta que só informa a entrada, sem leitura nem gravação de cache.
fn uncached() -> Reply {
    Reply::sse(message_start("msg_1", 400) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1))
}

/// Manda o prompt à thread, espera o turno e devolve os eventos dele.
async fn again(env: &Env, thread: ThreadId, prompt: Prompt) -> Vec<TurnEvent> {
    let handle = env
        .runtime
        .prompt_thread(thread, prompt)
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await.0
}

/// Os eventos de cache do transcript da thread, na ordem.
fn cache_events(env: &Env, thread: ThreadId) -> Vec<CacheEvent> {
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| common::conversation(&record.messages))
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Cache(event) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

fn warnings(events: &[TurnEvent]) -> Vec<&CacheEvent> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::CacheBreak(event) => Some(event),
            _ => None,
        })
        .collect()
}

const fn observed(tokens: u64) -> CacheBaseline {
    CacheBaseline {
        kind: CacheBaselineKind::ObservedCacheActivity,
        input_tokens: tokens,
    }
}

/// As mensagens acrescentadas a partir de `start`; o primeiro turno de uma thread leva o prompt e o
/// bloco `<checkout-path>` (K40), então o turno seguinte acrescenta a partir da 2.
const fn appended(start: usize) -> CacheReason {
    CacheReason::Messages {
        change: MessageChange::Appended,
        start,
    }
}

/// As impressões dos requests de conversa da thread, na ordem do registro, sem as dos pedidos
/// auxiliares, que não têm.
fn conversation_stamps(env: &Env, thread: ThreadId) -> Vec<Option<CacheStamp>> {
    let db = env.other_connection();
    let stamps = db.cache_stamps(thread).unwrap();
    let records = db.request_usage(thread).unwrap();
    assert_eq!(stamps.len(), records.len());
    records
        .iter()
        .zip(stamps)
        .filter(|(record, stamp)| {
            if record.purpose == Purpose::Conversation {
                return true;
            }
            assert!(
                stamp.is_none(),
                "o pedido auxiliar {:?} tem impressão",
                record.purpose
            );
            false
        })
        .map(|(_, stamp)| stamp)
        .collect()
}

/// Os corpos dos requests de conversa da Messages API que o servidor recebeu, na ordem.
fn conversations(server: &TestServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|request| request.path == "/v1/messages")
        .map(common::Recorded::json)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_conversation_request_stores_a_print_of_names_and_hashes_without_its_text() {
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    let env = Env::new(&server).await;
    fs::write(env.instance().join("AGENTS.md"), "Regra secreta do teste.").unwrap();

    let (_, outcome) = finish(env.start("Um prompt bem particular").await).await;

    let thread = outcome.turn.thread_id;
    let stamps = conversation_stamps(&env, thread);
    assert_eq!(stamps.len(), 1);
    let stamp = stamps[0].as_ref().unwrap();
    assert!(
        stamp.explicit_marker,
        "a Anthropic manda o marcador explícito"
    );
    let sent = &conversations(&server)[0];
    let tools: Vec<_> = sent["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let printed: Vec<_> = stamp
        .print
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    assert_eq!(printed, tools);
    let sections: Vec<_> = stamp
        .print
        .system
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    assert_eq!(
        sections,
        [
            "base",
            "Model",
            "Checkout",
            "Settings",
            "Rules",
            "Environment",
            "External edits",
            "Subagents",
            "Skills"
        ]
    );
    let parameters = &stamp.print.parameters;
    assert_eq!(parameters.model, "claude-opus-5-5");
    assert_eq!(parameters.ttl, Some(CacheTtl::OneHour));
    // O prompt e o bloco `<checkout-path>` do primeiro turno (K40).
    assert_eq!(stamp.print.messages.len(), 2);
    let stored = serde_json::to_string(&stamp.print).unwrap();
    for text in [
        "Um prompt bem particular",
        "Regra secreta",
        "You are Trama",
        "description",
    ] {
        assert!(
            !stored.contains(text),
            "a impressão guarda {text}: {stored}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_reads_nothing_after_a_cached_one_is_a_break_with_the_reason_and_a_warning()
{
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    server.reply(cached(0, 520));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;
    fs::write(env.instance().join("AGENTS.md"), "Uma regra nova.").unwrap();
    env.clock.advance(MINUTE);

    let events = again(&env, thread, Prompt::text("De novo")).await;

    let expected = CacheEvent {
        kind: CacheEventKind::Break,
        reasons: vec![
            CacheReason::SystemSectionAdded {
                name: "Rules".to_owned(),
            },
            appended(2),
        ],
        predecessor: Some(CacheRelationship::SameThread),
        baseline: Some(observed(500)),
        cache_read: 0,
        cache_write: 520,
    };
    assert_eq!(cache_events(&env, thread), std::slice::from_ref(&expected));
    assert_eq!(warnings(&events), [&expected]);
    // Nada da detecção sai da máquina: só os dois requests de conversa chegaram ao servidor.
    assert_eq!(conversations(&server).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_section_changed_or_removed_is_named_and_a_normal_read_has_no_event() {
    let server = TestServer::start().await;
    for reply in [
        cached(0, 500),
        cached(500, 20),
        cached(0, 520),
        cached(0, 520),
    ] {
        server.reply(reply);
    }
    let env = Env::new(&server).await;
    let rules = env.instance().join("AGENTS.md");
    fs::write(&rules, "Uma regra.").unwrap();
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;

    again(&env, thread, Prompt::text("Lê o cache")).await;
    assert_eq!(cache_events(&env, thread), []);
    fs::write(&rules, "Outra regra.").unwrap();
    again(&env, thread, Prompt::text("Regra mudou")).await;
    fs::remove_file(&rules).unwrap();
    again(&env, thread, Prompt::text("Regra saiu")).await;

    let reasons: Vec<_> = cache_events(&env, thread)
        .into_iter()
        .map(|event| event.reasons[0].clone())
        .collect();
    assert_eq!(
        reasons,
        [
            CacheReason::SystemSectionChanged {
                name: "Rules".to_owned()
            },
            CacheReason::SystemSectionRemoved {
                name: "Rules".to_owned()
            },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_changed_is_named() {
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    server.reply(cached(0, 520));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;
    let sandbox = json!({ "sandbox": { "enabled": true } });
    fs::write(env.runtime.instance().settings(), sandbox.to_string()).unwrap();

    again(&env, thread, Prompt::text("De novo")).await;

    let sent = conversations(&server);
    let changed: Vec<_> = sent[1]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| !sent[0]["tools"].as_array().unwrap().contains(tool))
        .map(|tool| CacheReason::ToolChanged {
            name: tool["name"].as_str().unwrap().to_owned(),
        })
        .collect();
    assert!(
        !changed.is_empty(),
        "o sandbox muda a descrição de alguma tool"
    );
    let events = cache_events(&env, thread);
    assert_eq!(events.len(), 1);
    let tools: Vec<_> = events[0]
        .reasons
        .iter()
        .filter(|reason| matches!(reason, CacheReason::ToolChanged { .. }))
        .cloned()
        .collect();
    assert_eq!(tools, changed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ttl_that_expired_and_a_ttl_that_changed_are_breaks_without_a_warning_or_with_one() {
    let server = TestServer::start().await;
    for reply in [cached(0, 500), cached(0, 500), cached(0, 500)] {
        server.reply(reply);
    }
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;

    env.clock.advance(61 * MINUTE);
    let late = again(&env, thread, Prompt::text("Voltei")).await;
    let five = json!({ "providers": { "anthropic": { "prompt_cache": { "ttl": "5m" } } } });
    fs::write(env.runtime.instance().settings(), five.to_string()).unwrap();
    let changed = again(&env, thread, Prompt::text("Com 5 min")).await;

    let events = cache_events(&env, thread);
    assert_eq!(
        events[0].reasons,
        [
            CacheReason::TtlExpired {
                ttl: CacheTtl::OneHour,
                elapsed_ms: 61 * 60 * 1_000,
            },
            appended(2),
        ]
    );
    assert_eq!(warnings(&late), Vec::<&CacheEvent>::new());
    assert_eq!(
        events[1].reasons,
        [
            CacheReason::ParameterChanged {
                parameter: CacheParameter::Ttl
            },
            appended(4),
        ]
    );
    assert_eq!(warnings(&changed), [&events[1]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_marker_requests_that_neither_read_nor_wrote_cache_have_no_event() {
    let server = TestServer::start().await;
    server.reply(uncached());
    server.reply(uncached());
    server.reply(cached(0, 500));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;

    again(&env, thread, Prompt::text("De novo")).await;
    let events = again(&env, thread, Prompt::text("Agora cabe")).await;

    // A Anthropic informa a gravação: sem ela, o começo não coube no cache e não há o que ler.
    assert_eq!(cache_events(&env, thread), []);
    assert_eq!(warnings(&events), Vec::<&CacheEvent>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_switch_is_an_expected_miss_and_coming_back_compares_with_that_model() {
    let server = TestServer::start().await;
    for reply in [
        cached(0, 500),
        cached(0, 300),
        cached(0, 540),
        cached(540, 30),
    ] {
        server.reply(reply);
    }
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
        ]),
    );
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;
    let haiku = Prompt::text("No haiku").with_model("anthropic/claude-haiku-4-5".parse().unwrap());

    let switched = again(&env, thread, haiku).await;
    let opus = || Prompt::text("No opus").with_model("anthropic/claude-opus-5-5".parse().unwrap());
    again(&env, thread, opus()).await;
    again(&env, thread, opus()).await;

    let events = cache_events(&env, thread);
    assert_eq!(
        events,
        [
            CacheEvent {
                kind: CacheEventKind::ExpectedMiss,
                reasons: vec![CacheReason::ModelSwitch {
                    from: "anthropic/claude-opus-5-5".to_owned()
                }],
                predecessor: None,
                baseline: None,
                cache_read: 0,
                cache_write: 300,
            },
            // A volta compara com o primeiro turno, o último do opus.
            CacheEvent {
                kind: CacheEventKind::Break,
                reasons: vec![appended(2)],
                predecessor: Some(CacheRelationship::SameThread),
                baseline: Some(observed(500)),
                cache_read: 0,
                cache_write: 540,
            },
        ]
    );
    assert_eq!(warnings(&switched), Vec::<&CacheEvent>::new());
}

fn answer(text: &str) -> Reply {
    Reply::sse(
        message_start_with("msg_1", cache_usage(10, 0, 500, None))
            + &text_block(0, &[text])
            + &message_end("end_turn", 3),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_request_after_a_compaction_is_an_expected_miss_and_the_summary_is_left_out() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut model = listed("claude-haiku-4-5", 32_000);
    model["max_input_tokens"] = json!(20_000);
    server.always("GET", "/v1/models", listing(vec![model]));
    server.reply(answer(&"palavra ".repeat(12_500)));
    server.reply(answer("<summary>\nResumo da conversa.\n</summary>"));
    server.reply(answer("Continuando."));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model("anthropic/claude-haiku-4-5".parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let events = again(&env, thread, Prompt::text("Continue")).await;

    let stored = cache_events(&env, thread);
    assert_eq!(
        stored,
        [CacheEvent {
            kind: CacheEventKind::ExpectedMiss,
            reasons: vec![CacheReason::Compaction],
            predecessor: Some(CacheRelationship::SameThread),
            baseline: Some(observed(500)),
            cache_read: 0,
            cache_write: 500,
        }]
    );
    assert_eq!(warnings(&events), Vec::<&CacheEvent>::new());
    // O resumo fica no registro sem impressão.
    let db = env.other_connection();
    let purposes: Vec<_> = db
        .request_usage(thread)
        .unwrap()
        .into_iter()
        .map(|record| record.purpose)
        .zip(
            db.cache_stamps(thread)
                .unwrap()
                .into_iter()
                .map(|stamp| stamp.is_some()),
        )
        .filter(|(purpose, _)| *purpose != Purpose::Title)
        .collect();
    assert_eq!(
        purposes,
        [
            (Purpose::Conversation, true),
            (Purpose::CompactionSummary, false),
            (Purpose::Conversation, true),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_round_of_a_child_thread_compares_with_the_parent_thread() {
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    server.reply(cached(0, 200));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let parent = first.turn.thread_id;
    let mut db = env.other_connection();
    let version = db.thread(parent).unwrap().mutation_version;
    let child = db
        .child_thread(parent, &SessionId::new("sub_1"), version)
        .unwrap()
        .id;

    again(&env, child, Prompt::text("Na filha")).await;

    let events = cache_events(&env, child);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, CacheEventKind::Break);
    assert_eq!(events[0].predecessor, Some(CacheRelationship::ParentThread));
    assert_eq!(events[0].baseline, Some(observed(500)));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_record_without_a_print_is_not_a_predecessor() {
    let server = TestServer::start().await;
    server.reply(common::anthropic::api_error(
        400,
        "invalid_request_error",
        "ruim",
    ));
    server.reply(cached(0, 500));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;
    env.other_connection()
        .record_requests(&[RequestUsage {
            thread: Some(thread),
            round: None,
            attempt: 0,
            purpose: Purpose::Conversation,
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            usage: TokenUsage {
                input: 10,
                output: 1,
                cache_read: 0,
                cache_write: 500,
                cache_write_split: None,
            },
            pricing_tier: PricingTier::Standard,
            requested_ttl: Some(CacheTtl::OneHour),
            requested_at: common::START,
            local_day: "2025-11-16".to_owned(),
        }])
        .unwrap();

    again(&env, thread, Prompt::text("De novo")).await;

    assert_eq!(cache_events(&env, thread), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_compares_the_attempt_that_counted_and_the_event_comes_once() {
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    server.reply(
        Reply::sse(
            message_start_with("msg_2", cache_usage(10, 0, 510, None))
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Cut),
    );
    server.reply(cached(0, 520));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;

    let events = again(&env, thread, Prompt::text("De novo")).await;

    let stored = cache_events(&env, thread);
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(stored[0].cache_write, 520);
    assert_eq!(warnings(&events).len(), 1);
    let stamps: Vec<_> = conversation_stamps(&env, thread)
        .into_iter()
        .map(|stamp| stamp.is_some())
        .collect();
    assert_eq!(stamps, [true, false, true]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_whose_valid_attempt_reports_no_usage_is_not_compared() {
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    // A 1a tentativa da rodada mede só a gravação e cai; a que vale termina sem informar uso.
    server.reply(
        Reply::sse(
            message_start_with("msg_2", cache_usage(10, 0, 30_000, None))
                + &block_start(0, json!({ "type": "text", "text": "" })),
        )
        .ending(Ending::Cut),
    );
    server.reply(Reply::sse(
        message_start_with("msg_3", Value::Null)
            + &text_block(0, &["Oi"])
            + &common::sse(
                "message_delta",
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                }),
            )
            + &common::sse("message_stop", json!({ "type": "message_stop" })),
    ));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Oi").await).await;
    let thread = first.turn.thread_id;

    again(&env, thread, Prompt::text("De novo")).await;

    assert_eq!(cache_events(&env, thread), []);
}
