#![cfg(test)]

//! O processo do agente e o `initialize` do ACP v2, contra o agente falso.

use crate::common;

use common::{FakeAgent, Script, start, within};
use serde_json::json;
use trama_acp::{Agent, Error};

#[tokio::test]
async fn initialize_presents_trama_asks_for_v2_and_announces_only_auth_and_elicitation() {
    let fake = FakeAgent::new(Script::new().handshake());

    let _agent = start(&fake).await;

    assert_eq!(
        fake.params("initialize"),
        [json!({
            "protocolVersion": 2,
            "info": {"name": "trama", "title": "Trama", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {
                "auth": {"terminal": {}},
                "elicitation": {"form": {}, "url": {}},
            },
        })]
    );
}

#[tokio::test]
async fn an_agent_that_selects_neither_v2_nor_v1_is_refused_with_the_reason() {
    let fake = FakeAgent::new(Script::new().expect("initialize").reply(json!({
        "protocolVersion": 3,
        "info": {"name": "future-agent", "version": "9.0.0"},
        "capabilities": {},
    })));

    let refused = within(Agent::start(fake.command())).await.unwrap_err();

    assert!(
        matches!(refused, Error::UnsupportedProtocol { selected: 3 }),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "o agente não fala o ACP v2 nem o v1, as versões que o Trama usa: ele escolheu a versão 3"
    );
    assert_eq!(fake.launched().len(), 1);
}

#[tokio::test]
async fn an_agent_that_only_speaks_a_newer_version_is_refused_with_it() {
    let fake = FakeAgent::new(Script::new().expect("initialize").fail_with_data(
        -32600,
        "unsupported version",
        json!(
            "unsupported ACP protocol version 2; this endpoint only supports ACP protocol version 3"
        ),
    ));

    let refused = within(Agent::start(fake.command())).await.unwrap_err();

    assert!(
        matches!(refused, Error::UnsupportedProtocol { selected: 3 }),
        "{refused:?}"
    );
    assert_eq!(fake.launched().len(), 1);
}

#[tokio::test]
async fn an_agent_that_refuses_the_initialize_is_refused_with_its_reason() {
    let fake = FakeAgent::new(
        Script::new()
            .expect("initialize")
            .fail(-32022, "Unsupported protocol version"),
    );

    let refused = within(Agent::start(fake.command())).await.unwrap_err();

    assert_eq!(
        refused.to_string(),
        "o agente recusou o `initialize`: ACP error -32022: Unsupported protocol version"
    );
}

#[tokio::test]
async fn override_confere_a_versao_em_todo_inicio_inclusive_reinicio() {
    use trama_acp::AgentCommand;
    let initialize = |version: &str| {
        Script::new().expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "agente-falso", "version": version},
            "capabilities": {"session": {}},
        }))
    };
    for first in ["0.99.0", "0.100.0"] {
        let fake = FakeAgent::relaunching([initialize(first), initialize("0.99.0")]);
        let command = fake.command();
        let mut command_override =
            AgentCommand::from_override(command.program.as_os_str()).unwrap();
        command_override.args = command.args;
        let started = within(Agent::start(command_override)).await;
        let error = if first == "0.100.0" {
            let agent = started.unwrap();
            within(agent.restart_after_login()).await.unwrap_err()
        } else {
            started.unwrap_err()
        };
        assert!(
            matches!(error, Error::AdapterTooOld { ref reported } if reported == "0.99.0"),
            "{error:?}"
        );
        for launch in fake.launched() {
            common::gone(launch.pid).await;
        }
    }
}

#[tokio::test]
async fn a_program_that_does_not_exist_is_refused_with_the_program() {
    let refused = within(Agent::start(trama_acp::AgentCommand::new(
        "/trama-test/nao-existe/agy",
    )))
    .await
    .unwrap_err();

    assert!(
        refused
            .to_string()
            .starts_with("não deu para subir o agente `/trama-test/nao-existe/agy`: "),
        "{refused}"
    );
}
