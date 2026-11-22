#![cfg(test)]

//! Modos e modelos do agente como config options da sessão (G10).

use crate::common;

use common::{CHECKOUT, FakeAgent, Script, claude_meta, collect, session, start, within};
use serde_json::{Value, json};
use trama_acp::{CancellationToken, ConfigSetting, SessionSetup};
use trama_core::ThreadId;
use trama_core::external::{
    ConfigCategory, ConfigChoice, ConfigChoices, ConfigGroup, ConfigOption, ConfigValue,
};

fn choice(value: &str, name: &str) -> ConfigChoice {
    ConfigChoice {
        value: value.to_owned(),
        name: name.to_owned(),
        description: None,
    }
}

/// A opção de modelo da sessão, com `current` escolhido entre Sonnet e Opus.
fn model(current: &str) -> Value {
    json!({
        "configId": "model", "name": "Modelo", "category": "model",
        "type": "select", "currentValue": current,
        "options": [
            {"value": "sonnet", "name": "Sonnet"},
            {"value": "opus", "name": "Opus"},
        ],
    })
}

fn thinking(current: bool) -> Value {
    json!({
        "configId": "thinking", "name": "Pensamento", "category": "thought_level",
        "type": "boolean", "currentValue": current,
    })
}

/// O `session/new` que abre a `sess-1` com o modelo Sonnet e o pensamento ligado.
fn with_options(script: Script) -> Script {
    script
        .expect("session/new")
        .reply(json!({"sessionId": "sess-1", "configOptions": [model("sonnet"), thinking(true)]}))
}

fn model_option(current: &str) -> ConfigOption {
    ConfigOption {
        config_id: "model".to_owned(),
        name: "Modelo".to_owned(),
        description: None,
        category: Some(ConfigCategory::Model),
        value: ConfigValue::Select {
            current_value: current.to_owned(),
            choices: ConfigChoices::Ungrouped(vec![
                choice("sonnet", "Sonnet"),
                choice("opus", "Opus"),
            ]),
        },
    }
}

fn thinking_option(current: bool) -> ConfigOption {
    ConfigOption {
        config_id: "thinking".to_owned(),
        name: "Pensamento".to_owned(),
        description: None,
        category: Some(ConfigCategory::ThoughtLevel),
        value: ConfigValue::Boolean {
            current_value: current,
        },
    }
}

#[tokio::test]
async fn the_modes_and_models_of_the_session_arrive_as_config_options() {
    let fake = FakeAgent::new(Script::new().handshake().expect("session/new").reply(
        json!({"sessionId": "sess-1", "configOptions": [
            {
                "configId": "mode", "name": "Modo", "category": "mode",
                "type": "select", "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Padrão"},
                    {"value": "plan", "name": "Plano", "description": "Só planeja"},
                ],
            },
            {
                "configId": "model", "name": "Modelo", "category": "model",
                "type": "select", "currentValue": "sonnet",
                "options": [{"groupId": "claude", "name": "Claude", "options": [
                    {"value": "sonnet", "name": "Sonnet"},
                    {"value": "opus", "name": "Opus"},
                ]}],
            },
            {
                "configId": "context", "name": "Contexto", "category": "model_config",
                "type": "select", "currentValue": "200k",
                "options": [{"value": "200k", "name": "200 mil"}],
            },
            {
                "configId": "thinking", "name": "Pensamento",
                "description": "Pensa antes de responder", "category": "thought_level",
                "type": "boolean", "currentValue": true,
            },
            {
                "configId": "fast", "name": "Rápido", "category": "_speed",
                "type": "boolean", "currentValue": false,
            },
            {"configId": "zoom", "name": "Zoom", "type": "slider", "min": 0},
        ]}),
    ));

    let (_agent, session) = session(&fake).await;

    assert_eq!(
        session.config_options(),
        [
            ConfigOption {
                config_id: "mode".to_owned(),
                name: "Modo".to_owned(),
                description: None,
                category: Some(ConfigCategory::Mode),
                value: ConfigValue::Select {
                    current_value: "default".to_owned(),
                    choices: ConfigChoices::Ungrouped(vec![
                        choice("default", "Padrão"),
                        ConfigChoice {
                            description: Some("Só planeja".to_owned()),
                            ..choice("plan", "Plano")
                        },
                    ]),
                },
            },
            ConfigOption {
                config_id: "model".to_owned(),
                name: "Modelo".to_owned(),
                description: None,
                category: Some(ConfigCategory::Model),
                value: ConfigValue::Select {
                    current_value: "sonnet".to_owned(),
                    choices: ConfigChoices::Grouped(vec![ConfigGroup {
                        group_id: "claude".to_owned(),
                        name: "Claude".to_owned(),
                        choices: vec![choice("sonnet", "Sonnet"), choice("opus", "Opus")],
                    }]),
                },
            },
            ConfigOption {
                config_id: "context".to_owned(),
                name: "Contexto".to_owned(),
                description: None,
                category: Some(ConfigCategory::ModelConfig),
                value: ConfigValue::Select {
                    current_value: "200k".to_owned(),
                    choices: ConfigChoices::Ungrouped(vec![choice("200k", "200 mil")]),
                },
            },
            ConfigOption {
                config_id: "thinking".to_owned(),
                name: "Pensamento".to_owned(),
                description: Some("Pensa antes de responder".to_owned()),
                category: Some(ConfigCategory::ThoughtLevel),
                value: ConfigValue::Boolean {
                    current_value: true,
                },
            },
            // Categoria que o Trama não conhece fica sem categoria; tipo que ele não conhece fica
            // de fora.
            ConfigOption {
                config_id: "fast".to_owned(),
                name: "Rápido".to_owned(),
                description: None,
                category: None,
                value: ConfigValue::Boolean {
                    current_value: false,
                },
            },
        ]
    );
}

#[tokio::test]
async fn a_listed_value_goes_to_the_agent_and_the_session_takes_the_options_it_answers_with() {
    let fake = FakeAgent::new(
        with_options(Script::new().handshake())
            .expect("session/set_config_option")
            .reply(json!({"configOptions": [model("opus"), thinking(false)]})),
    );
    let (_agent, session) = session(&fake).await;

    within(session.set_config("model", ConfigSetting::Select("opus".to_owned())))
        .await
        .unwrap();

    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "model", "type": "id", "value": "opus"})]
    );
    assert_eq!(
        session.config_options(),
        [model_option("opus"), thinking_option(false)]
    );
}

#[tokio::test]
async fn a_value_outside_the_list_is_refused_with_the_reason_and_the_session_keeps_its_config() {
    let fake = FakeAgent::new(
        with_options(Script::new().handshake())
            .expect("session/set_config_option")
            .reply(json!({"configOptions": [model("sonnet"), thinking(false)]})),
    );
    let (_agent, session) = session(&fake).await;

    let unlisted = within(session.set_config("model", ConfigSetting::Select("gpt-5".to_owned())))
        .await
        .unwrap_err();
    let of_another_type = within(session.set_config("model", ConfigSetting::Boolean(true)))
        .await
        .unwrap_err();
    let unknown = within(session.set_config("speed", ConfigSetting::Boolean(true)))
        .await
        .unwrap_err();
    let kept = session.config_options();
    // O que o Trama mandasse antes deste pedido estaria no registro antes dele.
    within(session.set_config("thinking", ConfigSetting::Boolean(false)))
        .await
        .unwrap();

    assert_eq!(
        unlisted.to_string(),
        "a opção `model` não tem o valor `gpt-5`; a sessão ficou com a config atual"
    );
    assert_eq!(
        of_another_type.to_string(),
        "a opção `model` não tem o valor `true`; a sessão ficou com a config atual"
    );
    assert_eq!(
        unknown.to_string(),
        "a sessão não tem a opção `speed`; ela ficou com a config atual"
    );
    assert_eq!(kept, [model_option("sonnet"), thinking_option(true)]);
    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "thinking", "type": "boolean", "value": false})]
    );
}

#[tokio::test]
async fn a_value_the_agent_refuses_leaves_the_session_with_its_config() {
    let fake = FakeAgent::new(
        with_options(Script::new().handshake())
            .expect("session/set_config_option")
            .fail(-32602, "Invalid params"),
    );
    let (_agent, session) = session(&fake).await;

    let refused = within(session.set_config("model", ConfigSetting::Select("opus".to_owned())))
        .await
        .unwrap_err();

    assert_eq!(
        refused.to_string(),
        "o agente recusou o `session/set_config_option`: ACP error -32602: Invalid params"
    );
    assert_eq!(
        session.config_options(),
        [model_option("sonnet"), thinking_option(true)]
    );
}

#[tokio::test]
async fn the_desired_config_goes_in_the_session_new_when_the_agent_accepts_initial_config() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(json!({"session": {"options": {}}}))
            .expect("session/options")
            .reply(json!({"configOptions": [model("sonnet"), thinking(true)]}))
            .expect("session/new")
            .reply(
                json!({"sessionId": "sess-1", "configOptions": [model("opus"), thinking(false)]}),
            ),
    );
    let agent = start(&fake).await;
    let thread = ThreadId::new();
    let setup = SessionSetup::new(thread, CHECKOUT)
        .config("model", ConfigSetting::Select("opus".to_owned()))
        .config("thinking", ConfigSetting::Boolean(false));

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(
        fake.params("session/new"),
        [json!({
            "cwd": "/trama-test/workspace/repo",
            "configOptions": [
                {"configId": "model", "type": "id", "value": "opus"},
                {"configId": "thinking", "type": "boolean", "value": false},
            ],
            "_meta": claude_meta(thread),
        })]
    );
    assert_eq!(
        session.config_options(),
        [model_option("opus"), thinking_option(false)]
    );
}

#[tokio::test]
async fn without_initial_config_the_desired_config_goes_by_set_config_option_once_the_session_opens()
 {
    let fake = FakeAgent::new(
        with_options(Script::new().handshake())
            .expect("session/set_config_option")
            .reply(json!({"configOptions": [model("opus"), thinking(true)]})),
    );
    let agent = start(&fake).await;
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT)
        .config("effort", ConfigSetting::Select("max".to_owned()))
        .config("thinking", ConfigSetting::Select("always".to_owned()))
        .config("model", ConfigSetting::Select("opus".to_owned()));

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(fake.params("session/new")[0].get("configOptions"), None);
    // A opção que a sessão não tem e o valor fora da lista não vão para o agente.
    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "model", "type": "id", "value": "opus"})]
    );
    assert_eq!(
        session.config_options(),
        [model_option("opus"), thinking_option(true)]
    );
}

#[tokio::test]
async fn session_options_lists_the_models_before_there_is_a_session() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(json!({"session": {"options": {}}}))
            .expect("session/options")
            .reply(json!({"configOptions": [model("sonnet")]})),
    );
    let agent = start(&fake).await;

    let options = within(agent.session_options(CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(
        fake.params("session/options"),
        [json!({"cwd": "/trama-test/workspace/repo"})]
    );
    assert_eq!(options, Some(vec![model_option("sonnet")]));
}

#[tokio::test]
async fn an_agent_that_does_not_list_options_before_a_session_gets_nothing() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;

    let options = within(agent.session_options(CHECKOUT.as_ref()))
        .await
        .unwrap();
    // O que o Trama mandasse antes do `session/new` estaria no registro antes dele.
    within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(options, None);
    let methods: Vec<_> = fake
        .received()
        .into_iter()
        .map(|message| message["method"].clone())
        .collect();
    assert_eq!(methods, ["initialize", "session/new"]);
}

#[tokio::test]
async fn the_options_the_agent_updates_during_a_turn_become_those_of_the_session() {
    let fake = FakeAgent::new(
        with_options(Script::new().handshake())
            .accept_prompt("user-1")
            .update(
                "sess-1",
                json!({"sessionUpdate": "config_option_update", "configOptions": [model("opus")]}),
            )
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    collect(
        session
            .prompt("Troca para o Opus", CancellationToken::new())
            .unwrap(),
    )
    .await;
    let refused = within(session.set_config("thinking", ConfigSetting::Boolean(false)))
        .await
        .unwrap_err();

    assert_eq!(session.config_options(), [model_option("opus")]);
    assert_eq!(
        refused.to_string(),
        "a sessão não tem a opção `thinking`; ela ficou com a config atual"
    );
}

#[tokio::test]
async fn abertura_informa_configs_recusadas_e_preserva_os_valores_atuais() {
    let fake = FakeAgent::new(with_options(Script::new().handshake()));
    let agent = start(&fake).await;
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT)
        .config("model", ConfigSetting::Select("inexistente".into()));
    let session = within(agent.open_session(&setup)).await.unwrap();
    assert_eq!(
        session.config_options(),
        [model_option("sonnet"), thinking_option(true)]
    );
    assert_eq!(session.config_rejections().len(), 1);
    assert!(
        matches!(&session.config_rejections()[0], trama_acp::Error::UnlistedConfigValue { config_id, .. } if config_id == "model")
    );
    assert!(fake.params("session/set_config_option").is_empty());
}

#[tokio::test]
async fn config_inicial_e_conferida_antes_de_ser_enviada() {
    let fake = FakeAgent::new(with_options(
        Script::new()
            .handshake_with(json!({"session": {"options": {}}}))
            .expect("session/options")
            .reply(json!({"configOptions": [model("sonnet"), thinking(true)]})),
    ));
    let agent = start(&fake).await;
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT)
        .config("model", ConfigSetting::Select("inexistente".into()))
        .config("ausente", ConfigSetting::Boolean(true));
    let session = within(agent.open_session(&setup)).await.unwrap();
    assert_eq!(
        session.config_options(),
        [model_option("sonnet"), thinking_option(true)]
    );
    assert_eq!(session.config_rejections().len(), 2);
    assert!(matches!(
        &session.config_rejections()[0],
        trama_acp::Error::UnlistedConfigValue { .. }
    ));
    assert!(matches!(
        &session.config_rejections()[1],
        trama_acp::Error::UnknownConfigOption { .. }
    ));
    assert!(
        fake.params("session/new")[0].get("configOptions").is_none(),
        "nenhuma escolha inválida deve ser enviada"
    );
    assert!(fake.params("session/set_config_option").is_empty());
}

#[tokio::test]
async fn resposta_de_config_nao_sobrescreve_notificacao_mais_nova() {
    let fake = FakeAgent::new(with_options(Script::new().handshake())
        .expect("session/set_config_option")
        .update("sess-1", json!({"sessionUpdate": "config_option_update", "configOptions": [model("sonnet"), thinking(false)]}))
        .reply(json!({"configOptions": [model("opus"), thinking(true)]})));
    let (_agent, session) = session(&fake).await;
    within(session.set_config("model", ConfigSetting::Select("opus".into())))
        .await
        .unwrap();
    assert_eq!(
        session.config_options(),
        [model_option("sonnet"), thinking_option(false)]
    );
}
