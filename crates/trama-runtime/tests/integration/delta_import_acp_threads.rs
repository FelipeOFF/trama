//! As threads dos agentes ACP do Delta (#194, L127): a thread do `claude-acp` entra como thread do
//! Claude Agent, com as mensagens, o thinking e as tool calls, e um aviso no fim de que o agente
//! não viu a conversa; o primeiro prompt abre uma sessão nova, sem retomar a do Delta. A thread
//! de um agente que o Trama não roda entra somente leitura e recusa o prompt com o motivo. Tudo
//! sobre o Delta falso de `common::delta` e o agente falso do `trama-acp`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_core::external::{
    ExternalBlock, ExternalContent, MessageKind, NoticeSeverity, ToolCallStatus, ToolKind,
};
use trama_core::{ContentBlock, ModelRef, ThreadId, Timestamp};
use trama_runtime::delta_import::formats::ThreadData;
use trama_runtime::delta_import::{
    AcpAgent, AgentMap, CliOutput, ImportReport, ImportStatus, NOTICE_KEY, Report, Target,
    TramaAgent, convert, export, import,
};
use trama_runtime::{CancellationToken, Prompt, RuntimeError, Settings};

use crate::common::agent::{FakeAgent, Script, model_option};
use crate::common::delta::{FakeCli, Transcript as Delta, acp_fields, listed, show_full, tree};
use crate::common::{Env, TestServer, finish};

const T0: i64 = 1_764_000_000_000;

/// Uma thread de agente ACP: a pessoa pede, o agente pensa, lê um arquivo e responde.
fn acp_thread() -> Delta {
    let mut delta = Delta::new();
    delta
        .user("Leia o main", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag-acp")
        .thinking("Preciso ler o arquivo")
        .acp_tool("toolu_1", "Read src/main.rs", "Read", "fn main() {}")
        .prose("O main está vazio.");
    delta
}

/// A mesma thread depois de crescer no Delta: outra pergunta, respondida.
fn grown_thread() -> Delta {
    let mut delta = acp_thread();
    delta
        .user("E o teste?", T0 + 20_000)
        .turn(T0 + 21_000, Some(T0 + 25_000), "ag-acp")
        .prose("Não há teste.");
    delta
}

/// As respostas do CLI do Delta para uma thread `th-acp` com o `data` dado.
fn responses(data: &Value) -> BTreeMap<String, CliOutput> {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    BTreeMap::from([
        (
            "thread list --json".to_owned(),
            ok(json!([listed("th-acp", "Claude", false)])),
        ),
        ("thread data th-acp --json".to_owned(), ok(data.clone())),
        (
            "thread show th-acp --format full".to_owned(),
            ok(show_full("th-acp", "Claude", 2, 0)),
        ),
        (
            "thread tree th-acp --json".to_owned(),
            ok(tree("th-acp", &[])),
        ),
    ])
}

async fn imported(env: &Env, data: &Value) -> ImportReport {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let target = Target {
        checkout: opened.opened.checkout.id,
        primary: None,
    };
    import(
        &env.runtime,
        &export(&FakeCli::new(responses(data))).unwrap(),
        target,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
}

fn created(report: &ImportReport) -> ThreadId {
    match &report.entries[0].status {
        ImportStatus::Imported(created) => created.thread,
        other => panic!("{other:?}"),
    }
}

/// Um bloco numa linha, para comparar o conteúdo dos turnos.
fn describe(block: &ContentBlock) -> String {
    match block {
        ContentBlock::Text { text } => format!("text: {text}"),
        ContentBlock::External(ExternalBlock::Message(message)) => {
            let kind = match message.kind {
                MessageKind::Agent => "agent",
                MessageKind::Thought => "thought",
                MessageKind::User => "user",
            };
            let texts: Vec<&str> = message
                .content
                .iter()
                .map(|part| match part {
                    ExternalContent::Text { text } => text.as_str(),
                    _ => "?",
                })
                .collect();
            format!("{kind}: {}", texts.join(""))
        }
        ContentBlock::External(ExternalBlock::ToolCall(card)) => format!(
            "tool {} {:?} {:?} {:?}",
            card.tool_call_id,
            card.name.as_deref(),
            card.title.as_deref(),
            card.kind,
        ),
        ContentBlock::External(ExternalBlock::Notice(notice)) => format!(
            "notice {:?}: {} / {}",
            notice.severity,
            notice.title,
            notice.description.as_deref().unwrap_or("")
        ),
        other => format!("{other:?}"),
    }
}

fn claude_agent() -> AcpAgent {
    AcpAgent {
        agent_id: Some("claude-acp".to_owned()),
        trama: Some(TramaAgent {
            provider: "claude-agent".to_owned(),
            name: "Claude Agent".to_owned(),
        }),
        read_only: None,
    }
}

#[test]
fn the_acp_tool_call_keeps_the_title_and_the_kind_the_agent_gave() {
    let data = ThreadData::from_value(acp_thread().data(&acp_fields("claude-acp", None))).unwrap();

    let converted = convert::thread(&data, Timestamp::from_millis(1), &BTreeMap::new());

    let blocks: Vec<String> = converted.turns[0]
        .segments
        .iter()
        .flat_map(|segment| &segment.content)
        .map(describe)
        .collect();
    assert_eq!(
        blocks,
        [
            "text: Leia o main",
            "thought: Preciso ler o arquivo",
            "tool toolu_1 Some(\"Read\") Some(\"Read src/main.rs\") Read",
            "agent: O main está vazio.",
        ]
    );
    assert_eq!(data.acp_model(), None);
    let with_model = ThreadData::from_value(
        acp_thread().data(&acp_fields("claude-acp", Some("claude-opus-4-5"))),
    )
    .unwrap();
    assert_eq!(with_model.acp_model().as_deref(), Some("claude-opus-4-5"));
    let as_object = ThreadData::from_value(
        acp_thread().data(&json!({"agent_actors": [{"key": "a", "value": {"identity":
            {"Acp": {"agent_id": "x", "model": {"id": "sonnet"}}}}}]})),
    )
    .unwrap();
    assert_eq!(as_object.acp_model().as_deref(), Some("sonnet"));
}

#[test]
fn every_acp_tool_kind_maps_to_the_trama_kind() {
    let kinds = [
        ("Read", ToolKind::Read),
        ("Edit", ToolKind::Edit),
        ("Delete", ToolKind::Delete),
        ("Move", ToolKind::Move),
        ("Search", ToolKind::Search),
        ("Execute", ToolKind::Execute),
        ("Think", ToolKind::Think),
        ("Fetch", ToolKind::Fetch),
        ("switch_mode", ToolKind::SwitchMode),
        ("Other", ToolKind::Other),
        ("Desconhecido", ToolKind::Other),
    ];
    for (name, kind) in kinds {
        let mut delta = Delta::new();
        delta
            .user("Oi", T0)
            .turn(T0, Some(T0), "ag-acp")
            .acp_tool("t", "  ", name, "");
        let data = ThreadData::from_value(delta.data(&acp_fields("claude-acp", None))).unwrap();
        let converted = convert::thread(&data, Timestamp::from_millis(1), &BTreeMap::new());
        let ContentBlock::External(ExternalBlock::ToolCall(card)) =
            &converted.turns[0].segments[2].content[0]
        else {
            panic!("{:?}", converted.turns[0].segments);
        };
        assert_eq!(card.kind, kind, "{name}");
        assert_eq!(
            card.title.as_deref(),
            Some("Read"),
            "um título vazio fica com o nome"
        );
    }
}

#[test]
fn a_tool_in_progress_keeps_its_acp_status_from_the_state() {
    let mut data = acp_thread().data(&acp_fields("claude-acp", None));
    let tool = data["messages"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|segment| segment["value"]["$variant"] == "ToolUse")
        .unwrap();
    tool["value"]["$value"]["state"]["$value"]["status"] = json!({"$variant": "InProgress"});
    let converted = convert::turns(
        &ThreadData::from_value(data).unwrap(),
        Timestamp::from_millis(1),
    );
    let status = converted.turns[0]
        .segments
        .iter()
        .flat_map(|segment| &segment.content)
        .find_map(|block| match block {
            ContentBlock::External(ExternalBlock::ToolCall(call)) => Some(call.status),
            _ => None,
        });
    assert_eq!(status, Some(ToolCallStatus::InProgress));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_keeps_native_and_acp_models_from_each_actor() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut delta = Delta::new();
    delta
        .user("First", T0)
        .turn(T0 + 1, Some(T0 + 2), "native")
        .prose("First answer")
        .user("Second", T0 + 3)
        .turn(T0 + 4, Some(T0 + 5), "ag-acp")
        .prose("Second answer");
    let mut fields = acp_fields("claude-acp", Some("claude-opus-4-5"));
    fields["agent_actors"].as_array_mut().unwrap().insert(
        0,
        json!({
            "key": {"$variant": "Actor", "$value": "native"},
            "value": {"model": {"provider": "delta", "model": "model-in-native-turn"}}
        }),
    );
    let thread = created(&imported(&env, &delta.data(&fields)).await);
    let transcript = env.runtime.transcript(thread).await.unwrap();
    assert_eq!(
        transcript.turns[0].turn.model,
        ModelRef::new("delta", "model-in-native-turn")
    );
    assert_eq!(
        transcript.turns[1].turn.model,
        ModelRef::new("claude-agent", "claude-opus-4-5")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_native_provider_id_matching_an_acp_agent_does_not_route_the_thread_to_acp() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_setting("agents.gemini-acp", json!({"command": "gemini"}))
    })
    .await;
    let data = acp_thread().data(&json!({
        "harness_selection": "Delta",
        "model": {"provider": "gemini-acp", "model": "claude-opus-5-5"}
    }));
    let thread = created(&imported(&env, &data).await);
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let chosen = env
        .runtime
        .choose_model(opened.opened.checkout.workspace_id, Some(thread), None)
        .await
        .unwrap();
    assert_eq!(chosen.spec.provider, "anthropic");
    assert_eq!(chosen.spec.model, "claude-opus-5-5");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_acp_thread_enters_as_a_claude_agent_thread_with_the_notice_at_the_end() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let data = acp_thread().data(&acp_fields("claude-acp", Some("claude-opus-4-5")));

    let report = imported(&env, &data).await;

    let thread = created(&report);
    let transcript = env.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 2);
    for record in &transcript.turns {
        assert_eq!(
            record.turn.model,
            ModelRef::new("claude-agent", "claude-opus-4-5")
        );
    }
    let blocks: Vec<Vec<String>> = transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .map(|message| message.content.iter().map(describe).collect())
        .collect();
    assert_eq!(
        blocks,
        [
            vec!["text: Leia o main".to_owned()],
            vec![
                "thought: Preciso ler o arquivo".to_owned(),
                "tool toolu_1 Some(\"Read\") Some(\"Read src/main.rs\") Read".to_owned(),
                "agent: O main está vazio.".to_owned(),
            ],
            vec![
                "notice Warning: Claude Agent hasn't seen this conversation / This thread was \
                 imported from Delta. Your next message starts a new Claude Agent session with \
                 the conversation so far."
                    .to_owned()
            ],
        ]
    );
    let db = env.other_connection();
    assert_eq!(db.session_binding(thread).unwrap(), None);
    assert_eq!(db.imported_read_only(thread).unwrap(), None);
    assert_eq!(report.entries[0].agent, Some(claude_agent()));
    let lines = report.json_lines();
    assert_eq!(
        lines[0]["acp"],
        json!({"delta_agent": "claude-acp", "trama_agent": "claude-agent", "read_only": null})
    );
    assert_eq!(
        (lines[0]["turns"].clone(), lines[0]["segments"].clone()),
        (json!(2), json!(6))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_import_changes_nothing_and_a_grown_thread_receives_only_the_new_turn() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let fields = acp_fields("claude-acp", None);
    let thread = created(&imported(&env, &acp_thread().data(&fields)).await);
    let before = env.runtime.transcript(thread).await.unwrap();

    let again = imported(&env, &acp_thread().data(&fields)).await;

    assert_eq!(again.entries[0].status, ImportStatus::Unchanged(thread));
    assert_eq!(env.runtime.transcript(thread).await.unwrap(), before);

    let grown = imported(&env, &grown_thread().data(&fields)).await;

    let ImportStatus::Updated(updated) = &grown.entries[0].status else {
        panic!("{grown:?}");
    };
    assert_eq!((updated.turns, updated.segments), (1, 3));
    let transcript = env.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 3);
    assert_eq!(transcript.turns[0], before.turns[0]);
    assert_eq!(transcript.turns[1].turn.index, 1);
    assert_eq!(transcript.turns[2].turn.index, 2);
    assert_eq!(transcript.turns[2].turn.id, before.turns[1].turn.id);
    assert_eq!(transcript.turns[2].messages, before.turns[1].messages);
    assert_eq!(
        transcript.turns[1].turn.model,
        ModelRef::new("claude-agent", "default")
    );
    let notices = transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .filter(|block| matches!(block, ContentBlock::External(ExternalBlock::Notice(_))))
        .count();
    assert_eq!(notices, 1, "o aviso não se repete");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_prompt_opens_a_new_claude_agent_session_with_the_conversation() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-novo", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-novo", "msg-1", "Continuando")
        .idle("sess-novo", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let mut delta = acp_thread();
    let output = "x".repeat(64 * 1024);
    for index in 0..16 {
        delta.acp_tool(
            &format!("large-{index}"),
            "Read large output",
            "Read",
            &output,
        );
    }
    let data = delta.data(&acp_fields("claude-acp", Some("claude-opus-4-5")));
    let thread = created(&imported(&env, &data).await);

    let sent = env
        .runtime
        .prompt_thread(thread, Prompt::text("Continue"))
        .await
        .unwrap();
    let (_, outcome) = finish(sent.started().unwrap()).await;

    assert_eq!(
        outcome.turn.model,
        ModelRef::new("claude-agent", "default"),
        "the agent's own model, since it may not offer the one of the Delta session"
    );
    assert_eq!(fake.params("session/new").len(), 1);
    assert!(fake.params("session/load").is_empty());
    assert!(fake.params("session/resume").is_empty());
    let prompt = fake.params("session/prompt");
    let text: Vec<&str> = prompt[0]["prompt"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect();
    let history = text[0];
    assert!(history.starts_with("<trama-thread-history>"), "{history}");
    assert!(history.contains("Leia o main"), "{history}");
    assert!(history.contains("O main está vazio."), "{history}");
    assert_eq!(history.matches(&output).count(), 16);
    eprintln!(
        "Synthetic 1 MiB transcript handoff: {} UTF-8 bytes",
        history.len()
    );
    assert!(
        !history.contains("hasn't seen this conversation"),
        "{history}"
    );
    let binding = env.other_connection().session_binding(thread).unwrap();
    assert_eq!(binding.unwrap().session_id.to_string(), "sess-novo");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_an_agent_the_trama_does_not_run_is_read_only_with_the_reason() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let data = acp_thread().data(&acp_fields("gemini-acp", Some("gemini-3-pro")));

    let report = imported(&env, &data).await;

    let thread = created(&report);
    let transcript = env.runtime.transcript(thread).await.unwrap();
    assert_eq!(
        transcript.turns[0].turn.model,
        ModelRef::new("gemini-acp", "gemini-3-pro")
    );
    let reason = "It ran on gemini-acp in Delta, and Trama has no equivalent agent, so it can't \
                  be continued here.";
    let last = transcript.turns.last().unwrap();
    assert_eq!(
        last.messages[0]
            .content
            .iter()
            .map(describe)
            .collect::<Vec<_>>(),
        [format!(
            "notice Warning: This thread is read-only / {reason}"
        )]
    );
    let db = env.other_connection();
    assert_eq!(
        db.imported_read_only(thread).unwrap().as_deref(),
        Some(reason)
    );
    let refused = env
        .runtime
        .prompt_thread(thread, Prompt::text("Continue"))
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, RuntimeError::ImportedReadOnly { reason: why, .. } if why == reason),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("somente leitura"), "{refused}");
    let sent_now = env.runtime.send_now(thread, Prompt::text("Continue")).await;
    assert!(matches!(
        sent_now,
        Err(RuntimeError::ImportedReadOnly { .. })
    ));
    let original_prompt = transcript.turns[0].messages[0].id;
    let edited = env
        .runtime
        .edit_message(thread, original_prompt, Prompt::text("Edited"))
        .await;
    assert!(matches!(edited, Err(RuntimeError::ImportedReadOnly { .. })));
    let fork = env.runtime.fork_thread(thread, None).await.unwrap();
    assert_eq!(db.imported_read_only(fork.id).unwrap(), None);
    let lines = report.json_lines();
    assert_eq!(lines[0]["acp"]["delta_agent"], "gemini-acp");
    assert_eq!(lines[0]["acp"]["trama_agent"], Value::Null);
    assert_eq!(lines[0]["acp"]["read_only"], reason);
    assert_eq!(
        report.entries[0].agent.as_ref().unwrap().describe(),
        "agente ACP gemini-acp do Delta, sem equivalente no Trama: entra somente leitura"
    );

    std::fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"gemini-acp": {"command": "gemini"}}}).to_string(),
    )
    .unwrap();
    let again = imported(&env, &data).await;
    assert_eq!(again.entries[0].status, ImportStatus::Unchanged(thread));
    assert_eq!(again.json_lines()[0]["acp"], lines[0]["acp"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_a_declared_agent_continues_in_it() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_setting(
            "agents.gemini-acp",
            json!({"command": "gemini", "args": ["--acp"]}),
        )
    })
    .await;
    let data = acp_thread().data(&acp_fields("gemini-acp", None));

    let report = imported(&env, &data).await;

    let thread = created(&report);
    let transcript = env.runtime.transcript(thread).await.unwrap();
    assert_eq!(
        transcript.turns[0].turn.model,
        ModelRef::new("gemini-acp", "default")
    );
    assert_eq!(
        env.other_connection().imported_read_only(thread).unwrap(),
        None
    );
    let agent = report.entries[0].agent.as_ref().unwrap();
    assert_eq!(
        agent.describe(),
        "agente ACP gemini-acp do Delta: continua no gemini-acp, numa sessão nova"
    );
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let chosen = env
        .runtime
        .choose_model(opened.opened.checkout.workspace_id, Some(thread), None)
        .await
        .unwrap();
    assert_eq!(
        (chosen.spec.provider.as_str(), chosen.spec.model.as_str()),
        ("gemini-acp", "default")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_a_known_agent_of_the_registry_continues_in_the_agent_of_the_same_id() {
    let server = TestServer::start().await;
    for (id, name, model) in [
        ("codex-acp", "Codex", "gpt-5.5"),
        ("gemini", "Gemini CLI", "gemini-3-pro"),
        ("antigravity-acp", "Google Antigravity", "default"),
        ("kimi-code", "Kimi Code", "default"),
        ("grok-build", "Grok Build", "grok-build"),
    ] {
        let env = Env::new(&server).await;
        let data = acp_thread().data(&acp_fields(id, Some(model)));

        let report = imported(&env, &data).await;

        let thread = created(&report);
        let transcript = env.runtime.transcript(thread).await.unwrap();
        assert_eq!(transcript.turns[0].turn.model, ModelRef::new(id, model));
        assert_eq!(
            env.other_connection().imported_read_only(thread).unwrap(),
            None
        );
        let agent = report.entries[0].agent.as_ref().unwrap();
        assert_eq!(
            agent.describe(),
            format!("agente ACP {id} do Delta: continua no {name}, numa sessão nova")
        );
        let last = transcript.turns.last().unwrap();
        assert_eq!(
            describe(&last.messages[0].content[0]),
            format!(
                "notice Warning: {name} hasn't seen this conversation / This thread was imported from \
                 Delta. Your next message starts a new {name} session with the conversation so far."
            )
        );
    }
}

#[test]
fn the_dry_run_says_which_agent_continues_each_acp_thread() {
    let mut responses = responses(&acp_thread().data(&acp_fields("claude-acp", None)));
    let ok = |value: Value| CliOutput::Success(value.to_string());
    responses.insert(
        "thread list --json".to_owned(),
        ok(json!([
            listed("th-acp", "Claude", false),
            listed("th-other", "Outro", false),
            listed("th-anon", "Sem id", false)
        ])),
    );
    let mut other = |id: &str, fields: Value| {
        responses.insert(
            format!("thread data {id} --json"),
            ok(acp_thread().data(&fields)),
        );
        responses.insert(
            format!("thread show {id} --format full"),
            ok(show_full(id, id, 2, 0)),
        );
        responses.insert(format!("thread tree {id} --json"), ok(tree(id, &[])));
    };
    other("th-other", acp_fields("outro-acp", None));
    other(
        "th-anon",
        json!({"harness_selection": {"$variant": "Acp", "$value": {}}}),
    );
    let exported = export(&FakeCli::new(responses)).unwrap();
    let settings = Settings::default().with(
        "agents",
        json!({"outro-acp": {"command": "outro-acp"}, "quebrado": {"command": " "}}),
    );

    let declared = Report::with_agents(&exported, &AgentMap::from_settings(&settings));
    let only_claude = Report::of(&exported);

    let acp = |report: &Report| -> Vec<Value> {
        report
            .json_lines()
            .iter()
            .take(3)
            .map(|line| line["acp"].clone())
            .collect()
    };
    assert_eq!(
        acp(&declared),
        [
            json!({"delta_agent": "claude-acp", "trama_agent": "claude-agent", "read_only": null}),
            json!({"delta_agent": "outro-acp", "trama_agent": "outro-acp", "read_only": null}),
            json!({
                "delta_agent": null,
                "trama_agent": null,
                "read_only": "It ran on an unknown ACP agent in Delta, and Trama has no \
                              equivalent agent, so it can't be continued here."
            }),
        ]
    );
    assert_eq!(acp(&only_claude)[1]["trama_agent"], Value::Null);
    assert_eq!(
        AgentMap::from_settings(&settings).resolve(Some("quebrado")),
        AcpAgent {
            agent_id: Some("quebrado".to_owned()),
            trama: None,
            read_only: Some("It ran on quebrado in Delta, and Trama has no equivalent agent, so it can't be continued here.".to_owned()),
        }
    );
    let anon = AgentMap::default().resolve(None);
    assert_eq!(anon.provider(), "acp");
    assert_eq!(
        anon.describe(),
        "agente ACP sem id do Delta, sem equivalente no Trama: entra somente leitura"
    );
    assert_eq!(NOTICE_KEY, "trama:acp-session-notice");
    assert_eq!(claude_agent().notice().severity, NoticeSeverity::Warning);
}
