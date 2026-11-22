//! Reconstruir um request não renova o orçamento nem reinicia a curva de retry da rodada.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::time::Duration;

use common::{Reply, TestServer, collect, message};
use trama_core::Role;
use trama_llm::custom::{CustomApi, CustomProvider};
use trama_llm::{
    Anthropic, CancellationToken, Gemini, OpenAi, Outcome, Provider, Request, RetryPolicy,
    StreamEvent,
};

fn provider(family: &str, server: &TestServer) -> Box<dyn Provider> {
    let retry = RetryPolicy {
        provider_delay: Duration::from_millis(1),
        jitter: 0.0,
        ..RetryPolicy::default()
    };
    match family {
        "messages" => Box::new(
            Anthropic::new("test-key")
                .with_base_url(server.base_url())
                .with_retry(retry),
        ),
        "responses" => Box::new(
            OpenAi::new("test-key")
                .with_base_url(server.base_url())
                .with_retry(retry),
        ),
        "gemini" => Box::new(
            Gemini::new("test-key")
                .with_base_url(server.base_url())
                .with_retry(retry),
        ),
        "chat" => Box::new(
            CustomProvider::new("local", server.base_url(), CustomApi::ChatCompletions)
                .with_retry(retry),
        ),
        _ => panic!("família sem fixture"),
    }
}

#[tokio::test]
async fn every_api_family_keeps_the_attempt_number_budget_and_backoff() {
    for family in ["messages", "responses", "gemini", "chat"] {
        let server = TestServer::start().await;
        server.reply(Reply::text(500, "temporary"));
        server.reply(Reply::text(500, "temporary"));
        let mut request = Request::new("test-model", vec![message(Role::User, "Oi")], 1024);
        let original = serde_json::to_value(&request).unwrap();
        request.retry_attempts = 3;
        assert_eq!(serde_json::to_value(&request).unwrap(), original);

        let events =
            collect(provider(family, &server).stream(request, CancellationToken::new())).await;

        let retries: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Retrying { attempt, wait, .. } => Some((*attempt, *wait)),
                _ => None,
            })
            .collect();
        assert_eq!(retries, [(4, Duration::from_millis(8))], "{family}");
        assert_eq!(server.requests().len(), 2, "{family}");
        assert!(matches!(
            events.last(),
            Some(StreamEvent::End(end)) if matches!(end.outcome, Outcome::Failed(_))
        ));
        assert!(server.requests()[0].json().get("retry_attempts").is_none());
    }
}
