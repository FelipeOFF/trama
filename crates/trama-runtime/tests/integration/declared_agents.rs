//! Os agentes ACP declarados nas settings (H35), pela API do runtime: o turno roda no agente com
//! o comando, os argumentos e o ambiente extra de `agents.<id>`, no ACP v2 ou no v1, com os
//! pedidos, as threads filhas, o título e o sync do checkout como no Claude Agent. O agente é o
//! falso do `trama-acp`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::ffi::OsString;

use common::agent::{FakeAgent, Script};
use common::{Env, TestServer, finish, next};
use serde_json::{Value, json};
use trama_core::{FailureCategory, ModelRef, StopReason, ThreadId, TurnState};
use trama_db::FileContent;
use trama_runtime::{
    ModelSpec, Options, PermissionAnswer, Prompt, RuntimeError, Sent, SettingsError, TurnEvent,
    TurnHandle,
};

/// O agente `agy` declarado com o executável do agente falso, o argumento `acp` e `AGY_TOKEN`.
fn declare(options: Options, command: impl Into<Value>) -> Options {
    options.with_setting(
        "agents.agy",
        json!({"command": command.into(), "args": ["acp"], "env": {"AGY_TOKEN": "segredo"}}),
    )
}

/// O ambiente do login shell nos testes, com uma chave da Anthropic que o agente não pode ver.
fn login_shell(path: &str) -> [(&'static str, OsString); 3] {
    [
        ("PATH", OsString::from(path)),
        ("HOME", OsString::from("/trama-test/home")),
        ("ANTHROPIC_API_KEY", OsString::from("do-login-shell")),
    ]
}

/// O runtime com o `agy` declarado no executável do agente falso.
async fn env_with(server: &TestServer, fake: &FakeAgent) -> Env {
    let command = fake.executable().display().to_string();
    Env::with(server, move |options| {
        declare(options, command).with_agent_environment(login_shell("/usr/bin:/bin"))
    })
    .await
}

async fn start(env: &Env, prompt: &str) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text(prompt).with_model(ModelSpec::new("agy", "default")),
        )
        .await
        .unwrap()
}

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_agent_runs_the_turn_with_its_command_arguments_and_extra_environment() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")]);
    let env = env_with(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(outcome.turn.model, ModelRef::new("agy", "default"));
    let launch = fake.launch(0);
    assert_eq!(
        launch["args"].as_array().unwrap().last(),
        Some(&json!("acp"))
    );
    let environment = &launch["env"];
    assert_eq!(environment["AGY_TOKEN"], "segredo");
    assert_eq!(environment["PATH"], "/usr/bin:/bin");
    assert_eq!(environment.get("ANTHROPIC_API_KEY"), None);
    assert_eq!(environment.get("CARGO"), None);
    assert_eq!(
        fake.params("session/new"),
        [json!({"cwd": env.project().canonicalize().unwrap()})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_command_is_looked_up_in_the_login_shell_path() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let dir = fake.executable().parent().unwrap().display().to_string();
    let env = Env::with(&server, move |options| {
        declare(options, "claude-agent-acp")
            .with_agent_environment(login_shell(&format!("/nada:{dir}:/usr/bin")))
    })
    .await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    assert_eq!(outcome.turn.state, completed());
}

/// O `agy` declarado pelo nome do agente falso, com o `PATH` do ambiente extra em `path`.
fn declare_with_path(options: Options, path: &str) -> Options {
    options.with_setting(
        "agents.agy",
        json!({"command": "claude-agent-acp", "env": {"PATH": path}}),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_command_is_looked_up_in_the_path_the_agent_runs_with() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let dir = fake.executable().parent().unwrap().display().to_string();
    let path = format!("{dir}:/usr/bin:/bin");
    let declared = path.clone();
    let env = Env::with(&server, move |options| {
        declare_with_path(options, &declared).with_agent_environment(login_shell("/usr/bin:/bin"))
    })
    .await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(fake.environment(0)["PATH"], path);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_path_without_the_command_fails_the_turn_naming_that_path() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()]);
    let dir = fake.executable().parent().unwrap().display().to_string();
    let env = Env::with(&server, move |options| {
        declare_with_path(options, "/usr/bin:/bin")
            .with_agent_environment(login_shell(&format!("{dir}:/usr/bin")))
    })
    .await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::NotFound,
            message: "o agente `agy` não subiu: o comando `claude-agent-acp` não está no PATH de \
                      `agents.agy.env`. O Trama não instala agentes declarados: instale o agente \
                      ou aponte `agents.agy.command` para o executável"
                .to_owned(),
            resume_at: None,
        }
    );
    assert_eq!(fake.launched(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_command_that_does_not_exist_fails_the_turn_with_the_command() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        declare(options, "agy-que-nao-existe").with_agent_environment(login_shell("/usr/bin"))
    })
    .await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::NotFound,
            message: "o agente `agy` não subiu: o comando `agy-que-nao-existe` não está no PATH \
                      do login shell. O Trama não instala agentes declarados: instale o agente ou \
                      aponte `agents.agy.command` para o executável"
                .to_owned(),
            resume_at: None,
        }
    );
}

/// O roteiro de um processo do ACP v1 até o `session/prompt` corrente, na sessão `session`.
fn v1_prompted(session: &str) -> Script {
    Script::handshake_v1()
        .expect("session/new")
        .reply(json!({"sessionId": session}))
        .expect("session/prompt")
}

/// Um pedaço de texto do agente sem `messageId`, como o ACP v1 manda.
fn v1_chunk(script: Script, session: &str, text: &str) -> Script {
    script.update(
        session,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_v1_agent_opens_a_new_session_on_another_runtime_with_the_transcript_it_has_not_seen() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        Script::handshake_v1(),
        v1_chunk(v1_prompted("s1"), "s1", "Olá").stop("end_turn"),
        Script::handshake_v1(),
        v1_chunk(v1_prompted("s2"), "s2", "De novo").stop("end_turn"),
    ]);
    let env = env_with(&server, &fake).await;
    let (_, first) = finish(start(&env, "Oi").await).await;
    let command = fake.executable().display().to_string();
    let other = env
        .other_runtime(&server, move |options| {
            declare(options, command).with_agent_environment(login_shell("/usr/bin:/bin"))
        })
        .await;

    let Sent::Started(handle) = other
        .prompt_thread(first.turn.thread_id, Prompt::text("E agora?"))
        .await
        .unwrap()
    else {
        panic!("o prompt devia abrir um turno");
    };
    let (_, second) = finish(handle).await;

    assert_eq!(first.turn.state, completed());
    assert_eq!(second.turn.state, completed());
    assert_eq!(second.turn.model, ModelRef::new("agy", "default"));
    assert!(fake.params("session/resume").is_empty());
    let prompts = fake.params("session/prompt");
    assert_eq!(
        common::without_path_prompt(&prompts[0]["prompt"]),
        json!([{"type": "text", "text": "Oi"}])
    );
    let handoff = prompts[1]["prompt"][0]["text"].as_str().unwrap();
    assert!(handoff.starts_with("<trama-thread-history>"), "{handoff}");
    assert!(handoff.contains("[user]\nOi"), "{handoff}");
    assert!(handoff.contains("[assistant]\nOlá"), "{handoff}");
    assert_eq!(
        prompts[1]["prompt"][1],
        json!({"type": "text", "text": "E agora?"})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_v1_agent_asks_permission_opens_a_child_thread_names_the_thread_and_writes_the_checkout()
{
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_v1(), Script::default()]);
    let env = env_with(&server, &fake).await;
    let checkout = env.project().canonicalize().unwrap();
    let script = v1_prompted("s1")
        .update(
            "s1",
            json!({"sessionUpdate": "session_info_update", "title": "Revisar o código"}),
        )
        .request(
            json!(7),
            "session/request_permission",
            json!({
                "sessionId": "s1",
                "toolCall": {"toolCallId": "t1", "title": "Escrever notas.md"},
                "options": [{"optionId": "allow", "name": "Permitir", "kind": "allow_once"}],
            }),
        )
        .response(json!(7))
        .write_file(&checkout.join("notas.md"), "feito\n")
        .update(
            "s1",
            json!({"sessionUpdate": "subagent_update", "sessionId": "c1", "title": "Revisor"}),
        );
    fake.script([
        Script::handshake_v1(),
        v1_chunk(v1_chunk(script, "c1", "Revisando"), "s1", "Pronto").stop("end_turn"),
    ]);

    let mut handle = start(&env, "Oi").await;
    let permission = loop {
        match next(&mut handle).await {
            Some(TurnEvent::Permission(permission)) => break permission,
            Some(_) => {}
            None => panic!("o turno acabou sem o pedido de permissão"),
        }
    };
    permission
        .answer(PermissionAnswer::Selected("allow".to_owned()))
        .unwrap();
    let (events, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(permission.request().title, "Escrever notas.md");
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow"}})]
    );
    let thread = outcome.turn.thread_id;
    let db = env.other_connection();
    assert_eq!(
        db.thread(thread).unwrap().title.as_deref(),
        Some("Revisar o código")
    );
    let child: Vec<ThreadId> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::ChildStarted { thread, .. } => Some(*thread),
            _ => None,
        })
        .collect();
    let tree = env.runtime.thread_tree(child[0]).await.unwrap();
    assert_eq!(tree.summary.thread.id, thread);
    assert_eq!(
        tree.children[0].summary.thread.title.as_deref(),
        Some("Revisor")
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::Synced { .. }))
    );
    let timeline = db
        .mounted_timeline(db.thread(thread).unwrap().checkout_id)
        .unwrap()
        .unwrap();
    let files = db.timeline_files(timeline.id).unwrap();
    let notes = files
        .iter()
        .find(|entry| entry.path == std::path::Path::new("notas.md"))
        .expect("o arquivo do agente não entrou na linha do tempo");
    assert_eq!(notes.content, FileContent::Text("feito\n".to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_path_that_does_not_exist_fails_the_turn_with_the_path() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        declare(options, "/trama-test/nao-existe/agy")
            .with_agent_environment(login_shell("/usr/bin"))
    })
    .await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    let TurnState::Failed {
        category, message, ..
    } = outcome.turn.state
    else {
        panic!("o turno devia falhar: {:?}", outcome.turn.state);
    };
    assert_eq!(category, FailureCategory::Unknown);
    assert!(
        message.starts_with("não deu para subir o agente `/trama-test/nao-existe/agy`: "),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_agent_that_needs_a_login_fails_the_turn_pointing_to_the_agent() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        Script::handshake_v1(),
        Script::handshake_v1()
            .expect("session/new")
            .fail(-32000, "Authentication required"),
    ]);
    let env = env_with(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "Oi").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::Authentication,
            message: "o agente precisa de login para `session/new`: ACP error -32000: \
                      Authentication required. Entre na conta pelo próprio agente `agy` e tente \
                      de novo."
                .to_owned(),
            resume_at: None,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declaration_that_does_not_hold_is_a_usage_error_before_the_thread_is_born() {
    let server = TestServer::start().await;
    for (id, declaration, message) in [
        (
            "agy",
            json!({"command": "agy", "argv": ["acp"]}),
            "unknown field `argv`",
        ),
        (
            "agy",
            json!({"command": "  "}),
            "o `command` precisa dizer o executável do agente",
        ),
        (
            "agy",
            json!({"command": "agy", "args": ["acp", "a\0b"]}),
            "um argumento do agente não pode ter o byte NUL",
        ),
        (
            "agy",
            json!({"command": "agy", "env": {"FOO=BAR": "1"}}),
            "o nome de uma variável de ambiente não pode ter `=` nem o byte NUL",
        ),
        (
            "agy",
            json!({"command": "agy", "env": {"FO\0O": "1"}}),
            "o nome de uma variável de ambiente não pode ter `=` nem o byte NUL",
        ),
        (
            "agy",
            json!({"command": "agy", "env": {"FOO": "a\0b"}}),
            "o valor de uma variável de ambiente não pode ter o byte NUL",
        ),
        (
            "anthropic",
            json!({"command": "agy"}),
            "o id `anthropic` já é de um provider do Trama; declare o agente com outro id",
        ),
        (
            "claude-agent",
            json!({"command": "agy"}),
            "`claude-agent` é o agente conhecido Claude Agent do Trama, que só aceita o interruptor \
             `enabled`; declare o seu agente com outro id",
        ),
        (
            "typesafe",
            json!({"command": "agy"}),
            "o id `typesafe` já é de uma credencial do Trama; declare o agente com outro id",
        ),
    ] {
        let key = format!("agents.{id}");
        let env = Env::with(&server, |options| options.with_setting(&key, declaration)).await;
        let opened = env.runtime.open_workspace(env.project()).await.unwrap();

        let refused = env
            .runtime
            .start_thread(
                opened.opened.checkout.id,
                Prompt::text("Oi").with_model(ModelSpec::new(id, "default")),
            )
            .await
            .unwrap_err();

        assert!(refused.is_usage(), "{refused:?}");
        assert!(
            matches!(&refused, RuntimeError::Settings(SettingsError::Invalid { key: found, message: m, .. })
                if *found == key && m.contains(message)),
            "{refused:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_section_that_is_not_an_object_is_a_usage_error() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_setting("agents", json!("agy"))
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("agy", "default")),
        )
        .await
        .unwrap_err();

    assert!(refused.is_usage(), "{refused:?}");
    assert!(
        matches!(&refused, RuntimeError::Settings(SettingsError::Invalid { key, message, .. })
            if key == "agents" && message.contains("precisa ser um objeto")),
        "{refused:?}"
    );
}

/// Grava o `agents.agy` nas settings da instância, com este `AGY_TOKEN`.
fn declare_in_file(env: &Env, fake: &FakeAgent, token: &str) {
    std::fs::write(
        env.instance().join("settings.json"),
        json!({"agents": {"agy": {"command": fake.executable(), "env": {"AGY_TOKEN": token}}}})
            .to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_share_the_declared_agent_until_its_declaration_changes() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        Script::handshake()
            .new_session("sess-1", &[])
            .accept_prompt()
            .idle("sess-1", "end_turn")
            .new_session("sess-2", &[])
            .accept_prompt()
            .idle("sess-2", "end_turn"),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with(&server, |options| {
        options.with_agent_environment(login_shell("/usr/bin:/bin"))
    })
    .await;
    declare_in_file(&env, &fake, "primeiro");

    let (_, first) = finish(start(&env, "Oi").await).await;
    let (_, second) = finish(start(&env, "Outra").await).await;
    declare_in_file(&env, &fake, "segundo");
    let Sent::Started(handle) = env
        .runtime
        .prompt_thread(first.turn.thread_id, Prompt::text("De novo"))
        .await
        .unwrap()
    else {
        panic!("o prompt devia abrir um turno");
    };
    let (_, third) = finish(handle).await;

    for outcome in [&first, &second, &third] {
        assert_eq!(outcome.turn.state, completed());
    }
    assert_eq!(fake.launched(), 2);
    assert_eq!(fake.environment(0)["AGY_TOKEN"], "primeiro");
    assert_eq!(fake.environment(1)["AGY_TOKEN"], "segundo");
    assert_eq!(fake.params("session/resume")[0]["sessionId"], "sess-1");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_declaration_restarts_the_agent_for_the_queued_turn_without_stopping_the_running_one()
 {
    let server = TestServer::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let go = scratch.path().join("pode-seguir");
    let fake = FakeAgent::new([
        Script::handshake()
            .new_session("sess-1", &[])
            .accept_prompt()
            .wait_for_file(&go)
            .chunk("sess-1", "msg-1", "Primeiro")
            .idle("sess-1", "end_turn"),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with(&server, |options| {
        options.with_agent_environment(login_shell("/usr/bin:/bin"))
    })
    .await;
    declare_in_file(&env, &fake, "primeiro");
    let handle = start(&env, "Oi").await;
    fake.wait_for("session/prompt").await;

    declare_in_file(&env, &fake, "segundo");
    let workspace = env.project().join(".trama").join("settings.json");
    std::fs::write(
        &workspace,
        json!({ "sandbox": { "enable": true } }).to_string(),
    )
    .unwrap();
    let sent = env
        .runtime
        .prompt_thread(handle.thread(), Prompt::text("De novo"))
        .await
        .unwrap();
    assert!(sent.queued().is_some(), "o prompt devia entrar na fila");
    std::fs::write(&go, "").unwrap();
    let (events, last) = finish(handle).await;

    let ended = events
        .iter()
        .find_map(|event| match event {
            TurnEvent::NextTurn { ended, .. } => Some(ended),
            _ => None,
        })
        .expect("a fila devia abrir o próximo turno");
    assert_eq!(ended.state, completed());
    assert_eq!(last.turn.state, completed());
    assert_eq!(fake.launched(), 2);
    assert_eq!(fake.environment(0)["AGY_TOKEN"], "primeiro");
    assert_eq!(fake.environment(1)["AGY_TOKEN"], "segundo");
    let rejected: Vec<&Vec<String>> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SettingsRejected { problems } => Some(problems),
            _ => None,
        })
        .collect();
    assert_eq!(rejected.len(), 1, "{events:?}");
    assert!(
        rejected[0][0].contains("a chave `enable` não existe"),
        "{rejected:?}"
    );
}
