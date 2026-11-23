//! O retry do stream pela Anthropic: as curvas, o aviso com o descarte do parcial, o corte do 429
//! e o cancelamento durante a espera (F03, F04, F05, F07, F21).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::anthropic::{
    MODEL, api_error, block_start, delta, error_event, failed, message_end, message_start, text,
    text_block, usage,
};
use common::{Ending, Reply, TestServer, collect, message, next};
use serde_json::json;
use trama_core::{Clock, FailureCategory, Role, StopReason, SystemClock, Timestamp};
use trama_llm::{
    Anthropic, CancellationToken, EventStream, Failure, Outcome, Provider, Request, RetryPolicy,
    StreamEnd, StreamEvent,
};

/// Uma política com esperas curtas e sem jitter, para os testes saberem cada espera.
const fn fast() -> RetryPolicy {
    RetryPolicy {
        provider_delay: Duration::from_millis(5),
        provider_max_delay: Duration::from_millis(20),
        provider_retries: 4,
        network_delay: Duration::from_millis(1),
        network_retries: 5,
        jitter: 0.0,
        rate_limit_cutoff: Duration::from_secs(60),
    }
}

fn ask_with(server: &TestServer, retry: RetryPolicy, cancel: CancellationToken) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    Anthropic::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(retry)
        .stream(request, cancel)
}

async fn ask(server: &TestServer, retry: RetryPolicy) -> Vec<StreamEvent> {
    collect(ask_with(server, retry, CancellationToken::new())).await
}

fn failure(category: FailureCategory, status: Option<u16>, message: &str) -> Failure {
    Failure::new(category, status, message)
}

#[tokio::test]
async fn a_failure_mid_stream_redoes_the_request_and_the_turn_usage_adds_the_discarded_attempt() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 9)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Meio" }))
            + &error_event("overloaded_error", "Overloaded"),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 9) + &text_block(0, &["Inteiro"]) + &message_end("end_turn", 4),
    ));

    let events = ask(&server, fast()).await;

    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "msg_1".to_owned()
            },
            StreamEvent::Usage(usage(9, 1)),
            StreamEvent::Text {
                index: 0,
                text: "Meio".to_owned()
            },
            StreamEvent::Retrying {
                attempt: 1,
                wait: Duration::from_millis(5),
                failure: failure(FailureCategory::Overloaded, None, "Overloaded"),
                usage: Some(usage(9, 1)),
            },
            StreamEvent::MessageStart {
                id: "msg_2".to_owned()
            },
            // O uso da tentativa descartada continua no uso do turno (F32).
            StreamEvent::Usage(usage(18, 2)),
            StreamEvent::Text {
                index: 0,
                text: "Inteiro".to_owned()
            },
            StreamEvent::Usage(usage(18, 5)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![text("Inteiro")],
                usage: Some(usage(18, 5)),
                attempts: vec![usage(9, 1), usage(9, 4)],
            }),
        ]
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].json(), requests[1].json());
}

/// As esperas dos avisos de retry, em ordem.
fn waits(events: &[StreamEvent]) -> Vec<Duration> {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Retrying { wait, .. } => Some(*wait),
            _ => None,
        })
        .collect()
}

const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

#[tokio::test]
async fn a_provider_error_doubles_the_wait_up_to_the_ceiling_and_gives_up_after_four_retries() {
    let server = TestServer::start().await;
    for _ in 0..5 {
        server.reply(api_error(500, "api_error", "Internal server error"));
    }

    let events = ask(&server, fast()).await;

    assert_eq!(waits(&events), [ms(5), ms(10), ms(20), ms(20)]);
    let attempts: Vec<u32> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Retrying { attempt, .. } => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, [1, 2, 3, 4]);
    let (failure, _) = failed(&events);
    assert_eq!(
        *failure,
        self::failure(
            FailureCategory::ServerError,
            Some(500),
            "Internal server error"
        )
    );
    assert_eq!(server.requests().len(), 5);
}

#[tokio::test]
async fn a_network_error_doubles_a_short_wait_and_gives_up_after_five_retries() {
    let server = TestServer::start().await;
    for _ in 0..6 {
        server.reply(Reply::sse(message_start("msg_1", 9)).ending(Ending::Cut));
    }

    let events = ask(&server, fast()).await;

    assert_eq!(waits(&events), [ms(1), ms(2), ms(4), ms(8), ms(16)]);
    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Network);
    assert_eq!(server.requests().len(), 6);
}

/// Uma resposta inteira com o texto `Oi`.
fn success() -> Reply {
    Reply::sse(message_start("msg_ok", 3) + &text_block(0, &["Oi"]) + &message_end("end_turn", 2))
}

/// Se o stream refez o request depois de `reply`: com a resposta certa na segunda tentativa, ele
/// termina concluído só quando repetiu.
async fn repeats(reply: Reply) -> bool {
    let server = TestServer::start().await;
    server.reply(reply);
    server.reply(success());
    let events = ask(&server, fast()).await;
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    let repeated = matches!(end.outcome, Outcome::Completed { .. });
    assert_eq!(server.requests().len(), if repeated { 2 } else { 1 });
    repeated
}

#[tokio::test]
async fn only_temporary_failures_repeat() {
    let cases = [
        (api_error(429, "rate_limit_error", "devagar"), true),
        (api_error(529, "overloaded_error", "Overloaded"), true),
        (api_error(504, "timeout_error", "demorou"), true),
        (api_error(500, "api_error", "quebrou"), true),
        // Pelo status, mesmo com uma categoria que não repete.
        (api_error(502, "brand_new_error", "?"), true),
        (Reply::text(408, "demorou"), true),
        (Reply::text(425, "cedo demais"), true),
        (api_error(429, "brand_new_error", "?"), true),
        // O corpo do erro cortado no meio é erro de rede.
        (
            api_error(400, "invalid_request_error", "torto").ending(Ending::Cut),
            true,
        ),
        (api_error(400, "invalid_request_error", "torto"), false),
        (api_error(401, "authentication_error", "sem chave"), false),
        (api_error(402, "billing_error", "pague"), false),
        // Saldo ou cota nunca repetem, nem com um status que repetiria.
        (api_error(503, "billing_error", "pague"), false),
        (api_error(403, "permission_error", "proibido"), false),
        (api_error(404, "not_found_error", "sumiu"), false),
        (api_error(409, "conflict_error", "conflito"), false),
        (api_error(413, "request_too_large", "grande"), false),
        (Reply::text(418, "sou um bule"), false),
        // A resposta ilegível não é erro de rede.
        (
            Reply::sse(message_start("msg_1", 9) + "event: ping\ndata: {\"type\n\n"),
            false,
        ),
    ];

    for (case, (reply, expected)) in cases.into_iter().enumerate() {
        assert_eq!(repeats(reply).await, expected, "caso {case}");
    }
}

/// Uma política em que a curva do provider é longa: uma repetição rápida só vem do `retry-after`.
const fn slow_curve() -> RetryPolicy {
    RetryPolicy {
        // Uma hora: muito além da paciência dos testes.
        provider_delay: Duration::from_secs(3600),
        provider_max_delay: Duration::from_secs(3600),
        ..fast()
    }
}

#[tokio::test]
async fn retry_after_in_whole_seconds_replaces_the_curve_and_makes_the_error_a_rate_limit() {
    let server = TestServer::start().await;
    server.reply(api_error(503, "overloaded_error", "Overloaded").header("retry-after", "0"));
    server.reply(success());

    let events = ask(&server, slow_curve()).await;

    let notices: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, StreamEvent::Retrying { .. }))
        .collect();
    assert_eq!(
        notices,
        [&StreamEvent::Retrying {
            attempt: 1,
            wait: Duration::ZERO,
            failure: Failure {
                retry_after: Some(Duration::ZERO),
                ..failure(FailureCategory::RateLimited, Some(503), "Overloaded")
            },
            usage: None,
        }]
    );
    assert!(matches!(
        events.last(),
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed { .. },
            ..
        }))
    ));
}

#[tokio::test]
async fn a_retry_after_that_is_not_a_whole_number_of_seconds_is_ignored() {
    for value in ["1.5", "Wed, 21 Oct 2015 07:28:00 GMT", "-1", "soon"] {
        let server = TestServer::start().await;
        server.reply(api_error(503, "overloaded_error", "Overloaded").header("retry-after", value));
        server.reply(success());

        let events = ask(&server, fast()).await;

        assert_eq!(
            events
                .iter()
                .find(|event| matches!(event, StreamEvent::Retrying { .. })),
            Some(&StreamEvent::Retrying {
                attempt: 1,
                wait: ms(5),
                failure: failure(FailureCategory::Overloaded, Some(503), "Overloaded"),
                usage: None,
            }),
            "{value}"
        );
    }
}

fn now() -> Timestamp {
    SystemClock.now()
}

fn plus(instant: Timestamp, duration: Duration) -> Timestamp {
    Timestamp::from_millis(instant.as_millis() + i64::try_from(duration.as_millis()).unwrap())
}

#[tokio::test]
async fn a_rate_limit_that_comes_back_in_more_than_sixty_seconds_ends_with_the_time_it_comes_back()
{
    let server = TestServer::start().await;
    server.reply(api_error(429, "rate_limit_error", "devagar").header("retry-after", "61"));
    let before = now();

    let events = ask(&server, fast()).await;

    let after = now();
    assert_eq!(waits(&events), []);
    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::RateLimited);
    assert_eq!(failure.retry_after, Some(Duration::from_secs(61)));
    let resume_at = failure
        .resume_at
        .expect("a falha não trouxe o horário de volta");
    let window = plus(before, Duration::from_secs(61))..=plus(after, Duration::from_secs(61));
    assert!(
        window.contains(&resume_at),
        "{resume_at:?} fora de {window:?}"
    );
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_rate_limit_that_comes_back_in_sixty_seconds_waits_inside_the_stream() {
    let server = TestServer::start().await;
    server.reply(api_error(429, "rate_limit_error", "devagar").header("retry-after", "60"));
    let cancel = CancellationToken::new();
    let mut stream = ask_with(&server, fast(), cancel.clone());

    let notice = next(&mut stream).await;
    cancel.cancel();

    assert_eq!(
        notice,
        Some(StreamEvent::Retrying {
            attempt: 1,
            wait: Duration::from_secs(60),
            failure: Failure {
                retry_after: Some(Duration::from_secs(60)),
                ..failure(FailureCategory::RateLimited, Some(429), "devagar")
            },
            usage: None,
        })
    );
}

#[tokio::test]
async fn a_rate_limit_without_retry_after_follows_the_curve_and_ends_without_a_time() {
    let server = TestServer::start().await;
    for _ in 0..5 {
        server.reply(api_error(429, "rate_limit_error", "devagar"));
    }

    let events = ask(&server, fast()).await;

    assert_eq!(waits(&events), [ms(5), ms(10), ms(20), ms(20)]);
    let (failure, _) = failed(&events);
    assert_eq!(
        *failure,
        self::failure(FailureCategory::RateLimited, Some(429), "devagar")
    );
    assert_eq!(failure.resume_at, None);
}

#[tokio::test]
async fn cancelling_while_waiting_for_a_retry_ends_at_once_with_the_usage_but_not_the_partial() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 9)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Meio" }))
            + &error_event("api_error", "quebrou"),
    ));
    let cancel = CancellationToken::new();
    let mut stream = ask_with(&server, slow_curve(), cancel.clone());

    while let Some(event) = next(&mut stream).await {
        if matches!(event, StreamEvent::Retrying { .. }) {
            break;
        }
    }
    cancel.cancel();

    let end = tokio::time::timeout(common::PATIENCE, stream.next())
        .await
        .expect("o cancelamento esperou o fim da espera");
    assert_eq!(
        end,
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Cancelled,
            content: vec![],
            usage: Some(usage(9, 1)),
            attempts: vec![usage(9, 1)],
        }))
    );
    assert_eq!(next(&mut stream).await, None);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn jitter_adds_up_to_its_fraction_to_each_wait() {
    let server = TestServer::start().await;
    for _ in 0..6 {
        server.reply(Reply::sse(message_start("msg_1", 9)).ending(Ending::Cut));
    }
    let policy = RetryPolicy {
        network_delay: ms(10),
        jitter: 0.1,
        ..fast()
    };

    let events = ask(&server, policy).await;

    let waits = waits(&events);
    let curve = [ms(10), ms(20), ms(40), ms(80), ms(160)];
    assert_eq!(waits.len(), curve.len());
    for (wait, base) in waits.iter().zip(curve) {
        assert!(
            (base..base.mul_f64(1.1)).contains(wait),
            "{wait:?} fora de {base:?} + 10%"
        );
    }
    assert_ne!(waits, curve, "nenhuma espera ganhou jitter");
}
