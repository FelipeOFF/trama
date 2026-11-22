//! A elicitation dos servidores MCP pela API do runtime (I32, I37, I40 do grill do M4b): no meio de
//! uma chamada a `invoke_mcp_tool`, a pergunta do servidor passa pelo hook `Elicitation`, chega a
//! quem lê o turno em [`TurnEvent::McpElicitation`], com o `Notification` de `elicitation_dialog`,
//! e a resposta passa pelo `ElicitationResult` antes de ir ao servidor. O servidor é o falso do
//! `trama-mcp`, nas duas revisões do protocolo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, PATIENCE, Reply, TestServer, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_runtime::{
    ElicitationAnswer, ElicitationMode, McpElicitationPrompt, TurnEvent, TurnHandle,
};

/// Um formulário com o campo `nome`.
fn form() -> Value {
    json!({
        "mode": "form",
        "message": "Qual o seu nome?",
        "requestedSchema": {
            "type": "object",
            "properties": {"nome": {"type": "string"}},
            "required": ["nome"],
        },
    })
}

/// Um servidor falso com a tool `pergunta`, que pergunta com estes parâmetros.
fn asking(elicit: &Value) -> FakeServer {
    FakeServer::new().tool_replying("pergunta", json!({"elicit": elicit}))
}

/// Uma pergunta como quem lê o turno a viu.
#[derive(Debug, PartialEq)]
struct Asked {
    server: String,
    message: String,
    mode: ElicitationMode,
}

/// Um turno em que o modelo chama as tools `pergunta` dos servidores, numa rodada.
struct Scene {
    server: TestServer,
    env: Env,
    scratch: TempDir,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// Grava as settings da instância com estes servidores, pelo nome, e estes hooks.
    fn settings(&self, servers: &[(&str, &FakeServer)], hooks: &Value) {
        let servers: serde_json::Map<String, Value> = servers
            .iter()
            .map(|(name, fake)| ((*name).to_owned(), fake.entry()))
            .collect();
        instance_settings(
            &self.env.instance(),
            &json!({"mcp": {"servers": servers}, "hooks": hooks}),
        );
    }

    /// Roda o turno em que o modelo chama `pergunta` em cada servidor, respondendo cada pergunta
    /// com `answer`; `None` larga a pergunta sem responder. Devolve as perguntas.
    async fn turn(
        &self,
        servers: &[&str],
        answer: impl Fn(&McpElicitationPrompt) -> Option<ElicitationAnswer>,
    ) -> Vec<Asked> {
        let blocks: String = servers
            .iter()
            .enumerate()
            .map(|(index, server)| {
                tool_use_block(
                    index,
                    &format!("toolu_{index}"),
                    "invoke_mcp_tool",
                    &json!({"tool_id": format!("{server}__pergunta"), "arguments": {}}),
                )
            })
            .collect();
        self.server.reply(Reply::sse(
            message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        follow(self.env.start("Pergunte").await, answer).await
    }

    /// O resultado da chamada `id` no último request.
    fn result(&self, id: &str) -> String {
        let request = self.server.requests().last().unwrap().json();
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
            .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
            .unwrap_or_else(|| panic!("o request não leva o resultado de {id}"))["content"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// Lê os eventos até o fim do turno, respondendo cada pergunta com `answer`.
async fn follow(
    mut handle: TurnHandle,
    answer: impl Fn(&McpElicitationPrompt) -> Option<ElicitationAnswer>,
) -> Vec<Asked> {
    tokio::time::timeout(PATIENCE, async move {
        let mut asked = Vec::new();
        while let Some(event) = handle.next_event().await {
            if let TurnEvent::McpElicitation(prompt) = event {
                asked.push(Asked {
                    server: prompt.server().to_owned(),
                    message: prompt.message().to_owned(),
                    mode: prompt.mode().clone(),
                });
                assert!(prompt.is_pending());
                if let Some(reply) = answer(&prompt) {
                    assert!(prompt.answer(reply));
                    assert!(!prompt.is_pending());
                }
            }
        }
        handle.outcome().await.unwrap();
        asked
    })
    .await
    .expect("o turno não terminou a tempo")
}

/// Um script executável em `dir`, com o corpo em bash, e o hook `command` que o roda.
fn script(dir: &Path, name: &str, body: &str) -> Value {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    json!({ "type": "command", "command": format!("'{}'", path.display()) })
}

/// Um hook que grava o stdin em `file` e responde `stdout`.
fn recording(dir: &Path, file: &Path, stdout: &str) -> Value {
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    script(
        dir,
        &format!("{name}.sh"),
        &format!("cat > '{}'\necho '{stdout}'", file.display()),
    )
}

/// O que um hook recebeu no stdin, sem os campos comuns.
fn received(file: &Path) -> Value {
    let mut input: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
    for common in ["session_id", "transcript_path", "cwd"] {
        input.as_object_mut().unwrap().remove(common);
    }
    input
}

/// O que um hook responde para decidir a pergunta.
fn deciding(event: &str, action: &str, content: &Value) -> String {
    json!({"hookSpecificOutput": {"hookEventName": event, "action": action, "content": content}})
        .to_string()
}

/// A capability de elicitation que o Trama declara: formulário e página.
fn capability() -> Value {
    json!({"form": {}, "url": {}})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_form_question_reaches_the_reader_of_the_turn_and_the_answer_goes_to_the_server() {
    let scene = Scene::new().await;
    let fake = asking(&form());
    let (notified, result) = (
        scene.scratch("notification.json"),
        scene.scratch("result.json"),
    );
    scene.settings(
        &[("fake", &fake)],
        &json!({
            "Notification": [{"matcher": "elicitation_dialog", "hooks": [recording(scene.scratch.path(), &notified, "")]}],
            "ElicitationResult": [{"matcher": "fake", "hooks": [recording(scene.scratch.path(), &result, "")]}],
        }),
    );

    let asked = scene
        .turn(&["fake"], |_| {
            Some(ElicitationAnswer::Accept(Some(
                json!({"nome": "Ana"}).as_object().cloned().unwrap(),
            )))
        })
        .await;

    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].server, "fake");
    assert_eq!(asked[0].message, "Qual o seu nome?");
    let ElicitationMode::Form { schema } = &asked[0].mode else {
        panic!("{asked:?}");
    };
    assert_eq!(schema["properties"]["nome"]["type"], "string");
    let answer = json!({"action": "accept", "content": {"nome": "Ana"}});
    assert_eq!(
        fake.elicitations(),
        [json!({"answer": answer, "elicitation": capability()})]
    );
    assert_eq!(scene.result("toolu_0"), format!("```\n{answer}\n```"));
    assert_eq!(
        received(&notified),
        json!({
            "hook_event_name": "Notification",
            "message": "Qual o seu nome?",
            "title": "O servidor MCP `fake` pede uma resposta",
            "notification_type": "elicitation_dialog",
        })
    );
    assert_eq!(
        received(&result),
        json!({
            "hook_event_name": "ElicitationResult",
            "mcp_server_name": "fake",
            "mode": "form",
            "action": "accept",
            "content": {"nome": "Ana"},
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_nobody_answers_goes_as_a_decline_also_to_a_server_of_the_old_revision() {
    let scene = Scene::new().await;
    let fake = asking(&json!({
        "mode": "url",
        "message": "Entre na conta",
        "url": "https://example.com/entrar",
        "elicitationId": "login-1",
    }))
    .legacy();
    let (seen, result) = (
        scene.scratch("elicitation.json"),
        scene.scratch("result.json"),
    );
    let dir = scene.scratch.path();
    scene.settings(
        &[("antigo", &fake)],
        &json!({
            "Elicitation": [{"hooks": [recording(dir, &seen, "")]}],
            "ElicitationResult": [{"hooks": [recording(dir, &result, "")]}],
        }),
    );

    let asked = scene.turn(&["antigo"], |_| None).await;

    assert_eq!(
        asked,
        [Asked {
            server: "antigo".to_owned(),
            message: "Entre na conta".to_owned(),
            mode: ElicitationMode::Url {
                elicitation_id: "login-1".to_owned(),
                url: "https://example.com/entrar".to_owned(),
            },
        }]
    );
    assert_eq!(
        fake.elicitations(),
        [json!({"answer": {"action": "decline"}, "elicitation": capability()})]
    );
    assert_eq!(
        received(&seen),
        json!({
            "hook_event_name": "Elicitation",
            "mcp_server_name": "antigo",
            "message": "Entre na conta",
            "mode": "url",
            "url": "https://example.com/entrar",
            "elicitation_id": "login-1",
        })
    );
    assert_eq!(
        received(&result),
        json!({
            "hook_event_name": "ElicitationResult",
            "mcp_server_name": "antigo",
            "mode": "url",
            "elicitation_id": "login-1",
            "action": "decline",
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_elicitation_hook_answers_in_place_of_the_person_and_a_decline_wins() {
    let scene = Scene::new().await;
    let (fake, other) = (asking(&form()), asking(&form()));
    let (seen, notified) = (
        scene.scratch("elicitation.json"),
        scene.scratch("notification.json"),
    );
    let dir = scene.scratch.path();
    let accept = deciding("Elicitation", "accept", &json!({"nome": "Bia"}));
    let decline = deciding("Elicitation", "decline", &json!({}));
    scene.settings(
        &[("fake", &fake), ("outro", &other)],
        &json!({
            "Elicitation": [
                {"matcher": "fake", "hooks": [recording(dir, &seen, &accept)]},
                {"matcher": "outro", "hooks": [
                    script(dir, "aceita.sh", &format!("echo '{accept}'")),
                    script(dir, "recusa.sh", &format!("echo '{decline}'")),
                ]},
            ],
            "Notification": [{"hooks": [recording(dir, &notified, "")]}],
        }),
    );

    let asked = scene.turn(&["fake", "outro"], |_| None).await;

    assert_eq!(asked, []);
    assert_eq!(
        fake.elicitations(),
        [
            json!({"answer": {"action": "accept", "content": {"nome": "Bia"}}, "elicitation": capability()})
        ]
    );
    assert_eq!(
        other.elicitations(),
        [json!({"answer": {"action": "decline"}, "elicitation": capability()})]
    );
    let input = received(&seen);
    assert_eq!(input["hook_event_name"], "Elicitation");
    assert_eq!(input["mcp_server_name"], "fake");
    assert_eq!(input["message"], "Qual o seu nome?");
    assert_eq!(input["mode"], "form");
    assert_eq!(
        input["requested_schema"]["properties"]["nome"]["type"],
        "string"
    );
    assert!(
        !notified.exists(),
        "o Notification disparou sem pergunta à pessoa"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_result_hook_sees_a_cancel_of_the_person_and_turns_it_into_a_decline() {
    let scene = Scene::new().await;
    let fake = asking(&form());
    let result = scene.scratch("result.json");
    let dir = scene.scratch.path();
    scene.settings(
        &[("fake", &fake)],
        &json!({"ElicitationResult": [{"hooks": [
            recording(dir, &result, ""),
            script(dir, "recusa.sh", "exit 2"),
        ]}]}),
    );

    let asked = scene
        .turn(&["fake"], |_| Some(ElicitationAnswer::Cancel))
        .await;

    assert_eq!(asked.len(), 1);
    assert_eq!(received(&result)["action"], "cancel");
    assert_eq!(
        fake.elicitations(),
        [json!({"answer": {"action": "decline"}, "elicitation": capability()})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_notification_of_a_link_question_is_an_elicitation_url_dialog() {
    let scene = Scene::new().await;
    let fake = asking(&json!({
        "mode": "url",
        "message": "Entre na conta",
        "url": "https://example.com/entrar",
        "elicitationId": "login-1",
    }));
    let (link, form) = (scene.scratch("link.json"), scene.scratch("form.json"));
    let dir = scene.scratch.path();
    scene.settings(
        &[("fake", &fake)],
        &json!({
            "Notification": [
                {"matcher": "elicitation_url_dialog", "hooks": [recording(dir, &link, "")]},
                {"matcher": "elicitation_dialog", "hooks": [recording(dir, &form, "")]},
            ],
        }),
    );

    scene.turn(&["fake"], |_| None).await;

    assert_eq!(
        received(&link),
        json!({
            "hook_event_name": "Notification",
            "message": "Entre na conta",
            "title": "O servidor MCP `fake` pede uma resposta",
            "notification_type": "elicitation_url_dialog",
        })
    );
    assert!(
        !form.exists(),
        "o Notification de formulário disparou na página"
    );
}
