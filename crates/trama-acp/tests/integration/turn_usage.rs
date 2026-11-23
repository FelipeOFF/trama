#![cfg(test)]

//! O uso que o agente informa no turno (J25): os tokens por modelo do `_meta` da atualização de
//! estado, o `usage` do fim do prompt e o custo acumulado da sessão chegam num
//! [`TurnEvent::Usage`], logo antes do fim.

use crate::common;

use common::{CHECKOUT, FakeAgent, Script, collect, session, within};
use serde_json::{Value, json};
use trama_acp::{Agent, CancellationToken, TurnEvent};
use trama_core::external::Cost;
use trama_core::{AgentUsage, ModelTokenCount, ThreadId, TokenUsage};

/// O `_meta` com os tokens por modelo em `quota.model_usage`, como o app de referência lê
/// (`docs/research/m5-reference.md` §6.2).
fn meta(models: Value) -> Value {
    json!({"_meta": {"quota": {"model_usage": models}}})
}

/// O `token_count` de um item, com as colunas da referência.
fn columns(input: u64, output: u64, cached_input: u64, cached_write: u64) -> Value {
    json!({
        "inputTokens": input, "outputTokens": output,
        "cachedInputTokens": cached_input, "cachedWriteTokens": cached_write,
    })
}

async fn turn(updates: Vec<Value>, idle: Value) -> Vec<TurnEvent> {
    let mut script = Script::new()
        .handshake()
        .new_session("sess-1")
        .accept_prompt("user-1")
        .running("sess-1");
    for update in updates {
        script = script.update("sess-1", update);
    }
    let fake = FakeAgent::new(script.update("sess-1", idle));
    let (_agent, session) = session(&fake).await;
    collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await
}

fn idle(extra: Value) -> Value {
    let mut idle =
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    if let (Value::Object(idle), Value::Object(extra)) = (&mut idle, extra) {
        idle.extend(extra);
    }
    idle
}

/// O uso do turno, que vem logo antes do fim.
fn reported(events: &[TurnEvent]) -> Option<AgentUsage> {
    let [before @ .., TurnEvent::End(_)] = events else {
        panic!("o turno não terminou: {events:?}");
    };
    match before.last() {
        Some(TurnEvent::Usage(usage)) => Some(usage.clone()),
        _ => None,
    }
}

fn count(
    model: &str,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
) -> ModelTokenCount {
    ModelTokenCount {
        model: model.to_owned(),
        tokens: TokenUsage {
            input,
            output,
            cache_read,
            cache_write,
            cache_write_split: None,
        },
    }
}

#[tokio::test]
async fn the_idle_meta_and_usage_and_the_last_cost_arrive_before_the_end() {
    let events = turn(
        vec![
            json!({
                "sessionUpdate": "usage_update", "used": 10, "size": 100,
                "cost": {"amount": 0.5, "currency": "USD"},
            }),
            json!({
                "sessionUpdate": "usage_update", "used": 20, "size": 100,
                "cost": {"amount": 0.75, "currency": "USD"},
            }),
            json!({"sessionUpdate": "usage_update", "used": 30, "size": 100}),
        ],
        idle(json!({
            "_meta": {"quota": {"model_usage": [
                {"model": "claude-opus-5-5[1m]", "token_count": columns(1200, 80, 5000, 300)},
                {"model": "claude-haiku-4-5", "token_count": {"inputTokens": 300}},
            ]}},
            "usage": {
                "totalTokens": 10, "inputTokens": 4, "outputTokens": 3, "thoughtTokens": 1,
                "cachedReadTokens": 1, "cachedWriteTokens": 1,
            },
        })),
    )
    .await;

    assert_eq!(
        reported(&events),
        Some(AgentUsage {
            models: vec![
                count("claude-opus-5-5", 1200, 80, 5000, 300),
                count("claude-haiku-4-5", 300, 0, 0, 0),
            ],
            turn: Some(TokenUsage {
                input: 4,
                output: 4,
                cache_read: 1,
                cache_write: 1,
                cache_write_split: None,
            }),
            cost: Some(Cost {
                amount: serde_json::Number::from_f64(0.75).unwrap(),
                currency: "USD".to_owned(),
            }),
        })
    );
}

#[tokio::test]
async fn a_turn_without_usage_ends_without_the_usage_event() {
    let events = turn(Vec::new(), idle(json!({"_meta": {"quota": {"outro": 1}}}))).await;

    assert_eq!(reported(&events), None);
}

#[tokio::test]
async fn items_without_a_model_name_or_unreadable_are_left_out_and_a_model_sums() {
    let events = turn(
        Vec::new(),
        idle(meta(json!([
            {"model": "", "token_count": columns(5, 0, 0, 0)},
            {"model": "claude\u{7}", "token_count": columns(5, 0, 0, 0)},
            {"model": "claude-opus-5-5", "token_count": columns(7, 1, 0, 0)},
            {"model": "claude-opus-5-5[1m]", "token_count": columns(3, 1, 2, 0)},
            {"model": "claude-sonnet-5-5[a][1m]", "token_count": {}},
            {"token_count": columns(9, 0, 0, 0)},
            {"model": "claude-haiku-4-5", "token_count": 9},
        ]))),
    )
    .await;

    assert_eq!(
        reported(&events),
        Some(AgentUsage {
            models: vec![
                count("claude-opus-5-5", 10, 2, 2, 0),
                // Os sufixos saem todos, pela mesma regra do modelo do turno.
                count("claude-sonnet-5-5", 0, 0, 0, 0),
            ],
            ..AgentUsage::default()
        })
    );
}

#[tokio::test]
async fn the_v1_prompt_response_brings_the_usage_and_the_meta() {
    let fake = FakeAgent::v1(
        Script::new()
            .handshake_v1()
            .expect("session/new")
            .reply(json!({"sessionId": "s1"}))
            .expect("session/prompt")
            .reply(json!({
                "stopReason": "end_turn",
                "usage": {"totalTokens": 9, "inputTokens": 6, "outputTokens": 3},
                "_meta": {"quota": {"model_usage": [
                    {"model": "gemini-3.1-pro-preview", "token_count": columns(9, 0, 0, 0)},
                ]}},
            })),
    );
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let session = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        reported(&events),
        Some(AgentUsage {
            models: vec![count("gemini-3.1-pro-preview", 9, 0, 0, 0)],
            turn: Some(TokenUsage {
                input: 6,
                output: 3,
                ..TokenUsage::default()
            }),
            cost: None,
        })
    );
}
