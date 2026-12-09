//! The options of an external agent in the composer's footer (#183): the mode, the thinking
//! level and the other config options the agent announces (G10). The thread keeps what the person
//! chose, and the next prompt on the agent sends each value that differs with
//! `session/set_config_option`, as the reference's desired `agent_config`.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, TestServer, finish};
use serde_json::{Value, json};
use trama_core::TurnState;
use trama_core::external::{ConfigCategory, ConfigOption, ConfigValue};
use trama_db::AgentOptionValue;
use trama_runtime::{ModelSpec, Prompt};

/// The modes the Claude Agent announces, with `current` chosen.
fn mode_option(current: &str) -> Value {
    json!({
        "configId": "mode", "name": "Mode", "category": "mode",
        "type": "select", "currentValue": current,
        "options": [
            {"value": "default", "name": "Manual", "description": "Always ask before making changes"},
            {"value": "plan", "name": "Plan", "description": "Create a plan before making changes"},
        ],
    })
}

/// A boolean option of the agent, as the Claude Agent's "Ultracode".
fn ultracode_option(current: bool) -> Value {
    json!({
        "configId": "ultracode", "name": "Ultracode",
        "description": "Dynamic workflows on every task, at any effort level",
        "type": "boolean", "currentValue": current,
    })
}

fn current(options: &[ConfigOption], id: &str) -> Option<ConfigValue> {
    options
        .iter()
        .find(|option| option.config_id == id)
        .map(|option| option.value.clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_options_chosen_for_the_agent_go_to_it_before_the_next_prompt() {
    let server = TestServer::start().await;
    let options = [
        model_option("default"),
        mode_option("default"),
        ultracode_option(false),
    ];
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &options)
        .accept_prompt()
        .idle("sess-1", "end_turn")
        .expect("session/set_config_option")
        .reply(json!({"configOptions": [model_option("default"), mode_option("plan"), ultracode_option(false)]}))
        .expect("session/set_config_option")
        .reply(json!({"configOptions": [model_option("default"), mode_option("plan"), ultracode_option(true)]}))
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    // The options leave out the model, which the model selector lists.
    let listed = env
        .runtime
        .agent_options(thread, "claude-agent")
        .await
        .unwrap();
    let ids: Vec<&str> = listed
        .iter()
        .map(|option| option.config_id.as_str())
        .collect();
    assert_eq!(ids, ["mode", "ultracode"]);
    assert_eq!(listed[0].category, Some(ConfigCategory::Mode));
    // A provider of the native agent has no options.
    assert!(
        env.runtime
            .agent_options(thread, "anthropic")
            .await
            .unwrap()
            .is_empty()
    );

    env.runtime
        .set_agent_option(
            thread,
            "claude-agent",
            "mode",
            AgentOptionValue::Select("plan".into()),
        )
        .await
        .unwrap();
    env.runtime
        .set_agent_option(
            thread,
            "claude-agent",
            "ultracode",
            AgentOptionValue::Boolean(true),
        )
        .await
        .unwrap();
    let listed = env
        .runtime
        .agent_options(thread, "claude-agent")
        .await
        .unwrap();
    assert!(matches!(
        current(&listed, "mode"),
        Some(ConfigValue::Select { current_value, .. }) if current_value == "plan"
    ));
    assert_eq!(
        current(&listed, "ultracode"),
        Some(ConfigValue::Boolean {
            current_value: true
        })
    );
    assert!(
        fake.params("session/set_config_option").is_empty(),
        "nothing goes before the prompt"
    );

    let (_, outcome) = finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Planeja"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    let sent = fake.params("session/set_config_option");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["configId"], "mode");
    assert_eq!(sent[0]["value"], "plan");
    assert_eq!(sent[1]["configId"], "ultracode");
    assert_eq!(sent[1]["value"], true);
    assert_eq!(fake.params("session/prompt").len(), 2);
}
