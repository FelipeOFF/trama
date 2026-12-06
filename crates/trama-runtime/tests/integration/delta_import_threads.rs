//! A gravação das threads do motor do Delta no Trama (#192): o `buffer` vira mensagens, thinking
//! e tool calls na ordem dele, a tag "Delta" é criada uma vez, a segunda importação não muda nada,
//! uma thread que cresceu recebe só o que é novo, e a thread continua no modelo dela quando um
//! provider do Trama o tem (L126). Tudo sobre o Delta falso de `common::delta`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_core::external::{ExternalBlock, ExternalContent, MessageKind};
use trama_core::{ContentBlock, ModelRef, Role, StopReason, Timestamp, TurnState};
use trama_runtime::delta_import::formats::ThreadData;
use trama_runtime::delta_import::{
    CliOutput, CommentsLeft, DeltaImportError, ImportReport, ImportStatus, Outcome, Report,
    SkipReason, Skipped, TAG, Target, convert, export, import,
};
use trama_runtime::{CancellationToken, ModelSource};

use crate::common::delta::{
    FakeCli, Transcript as Delta, anchor, listed, show_full, thread_data, tree,
};
use crate::common::{Env, TestServer};

const T0: i64 = 1_764_000_000_000;

/// A thread `th-main`: uma pergunta respondida com thinking, uma tool e texto, um aviso que o
/// import ainda não traz, e uma segunda pergunta sem resposta.
fn main_thread() -> Delta {
    let mut delta = Delta::new();
    delta
        .user("Leia o main", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("Vou olhar.")
        .thinking("Preciso ler o arquivo")
        .tool(
            "call-1",
            "{\"path\":\"src/main.rs\"}",
            "fn main() {}",
            "Succeeded",
        )
        .prose("O main está vazio.")
        .unsupported("Notice", "um aviso que não é do agente")
        .user("E o teste?", T0 + 20_000);
    delta
}

/// A thread `th-main` depois de crescer no Delta: a segunda pergunta recebeu resposta.
fn grown_thread() -> Delta {
    let mut delta = main_thread();
    delta
        .turn(T0 + 21_000, Some(T0 + 25_000), "ag1")
        .tool("call-2", "", "sem teste", "Failed")
        .prose("Não há teste.");
    delta
}

fn delta_data(delta: &Delta, model: (&str, &str)) -> Value {
    delta.data(&json!({
        "harness_selection": "Delta",
        "model": {"provider": model.0, "model": model.1},
        "name": "Main",
        "search_summary": {
            "generated_title": "Lê o main",
            "summary": "A pessoa pede para ler o main.",
            "keywords": ["main"],
            "intents": ["entender o main"]
        }
    }))
}

/// As respostas do CLI do Delta para `th-main`, com o `data` dado, `th-acp`, de um agente ACP, e
/// `th-empty`, vazia.
fn responses(main: &Value) -> BTreeMap<String, CliOutput> {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let mut responses = BTreeMap::new();
    let mut thread = |id: &str, data: Value| {
        responses.insert(format!("thread data {id} --json"), ok(data));
        responses.insert(
            format!("thread show {id} --format full"),
            ok(show_full(id, id, 2, 1)),
        );
        responses.insert(format!("thread tree {id} --json"), ok(tree(id, &[])));
    };
    thread("th-main", main.clone());
    let mut acp = Delta::new();
    acp.user("Oi", T0).turn(T0, Some(T0), "ag2").prose("Olá");
    thread(
        "th-acp",
        acp.data(&json!({"harness_selection": {"$variant": "Acp", "$value": {"agent_id": "claude-acp"}}})),
    );
    responses.insert(
        "thread data th-empty --json".to_owned(),
        ok(Delta::new().data(&json!({}))),
    );
    responses.insert(
        "thread list --json".to_owned(),
        ok(json!([
            listed("th-main", "", false),
            listed("th-acp", "ACP", false),
            listed("th-empty", "Vazia", false)
        ])),
    );
    responses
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
            "tool {} {:?} {:?} in={} out={}",
            card.tool_call_id,
            card.name,
            card.status,
            card.raw_input.clone().unwrap_or(Value::Null),
            card.raw_output.clone().unwrap_or(Value::Null),
        ),
        other => format!("{other:?}"),
    }
}

/// Desloca cada âncora resolvida de `value` por `by` bytes.
fn shift(value: &mut Value, by: u64) {
    match value {
        Value::Object(object) => {
            for (name, field) in object.iter_mut() {
                match field.as_u64() {
                    Some(offset) if name == "$resolved_offset" => *field = json!(offset + by),
                    _ => shift(field, by),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| shift(item, by)),
        _ => {}
    }
}

fn parsed(value: &Value) -> ThreadData {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn the_buffer_becomes_messages_thinking_and_tool_calls_in_its_order() {
    let data = parsed(&delta_data(&main_thread(), ("zed.dev", "gpt-5.6-sol")));

    let converted = convert::turns(&data, Timestamp::from_millis(1));

    assert_eq!(
        converted.left_out,
        BTreeMap::from([("Notice".to_owned(), 1)])
    );
    assert_eq!(converted.turns.len(), 2);
    let first = &converted.turns[0];
    assert_eq!(first.model, ModelRef::new("zed.dev", "gpt-5.6-sol"));
    assert_eq!(
        first.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(
        (first.started_at, first.finished_at),
        (
            Timestamp::from_millis(T0),
            Timestamp::from_millis(T0 + 9_000)
        )
    );
    let blocks: Vec<(Role, String, i64)> = first
        .segments
        .iter()
        .flat_map(|segment| {
            segment.content.iter().map(|block| {
                (
                    segment.role,
                    describe(block),
                    segment.created_at.as_millis(),
                )
            })
        })
        .collect();
    assert_eq!(
        blocks,
        [
            (Role::User, "text: Leia o main".to_owned(), T0),
            (Role::Assistant, "agent: Vou olhar.".to_owned(), T0 + 1_000),
            (
                Role::Assistant,
                "thought: Preciso ler o arquivo".to_owned(),
                T0 + 1_000
            ),
            (
                Role::Assistant,
                "tool call-1 Some(\"read_file\") Completed in={\"path\":\"src/main.rs\"} \
                 out=\"fn main() {}\""
                    .to_owned(),
                T0 + 1_000
            ),
            (
                Role::Assistant,
                "agent: O main está vazio.".to_owned(),
                T0 + 1_000
            ),
        ]
    );
    let second = &converted.turns[1];
    assert_eq!(second.state, TurnState::Cancelled);
    assert_eq!(second.started_at, Timestamp::from_millis(T0 + 20_000));
    assert_eq!(second.segments.len(), 1);
}

#[test]
fn the_buffer_preserves_content_and_excludes_only_reserved_ranges() {
    let mut delta = Delta::new();
    delta
        .user("  ação\n", T0)
        .turn(T0 + 10, Some(T0 + 20), "ag1")
        .prose("    código")
        .thinking("  pensar\n")
        .tool("tool", "{}", "resultado", "Succeeded")
        .prose("texto após a tool");
    let end = delta.buffer.len();
    delta.segments[0]["value"]["$value"]["enclosure"]["metadata"] = anchor(end as u64, "Right");
    delta.segments[3]["value"]["$value"]["layout"]["action_group_title_range"] =
        json!({"end": anchor(end as u64, "Right")});

    let converted = convert::turns(
        &parsed(&delta_data(&delta, ("zed.dev", "example"))),
        Timestamp::from_millis(1),
    );
    let blocks: Vec<_> = converted.turns[0]
        .segments
        .iter()
        .flat_map(|segment| segment.content.iter().map(describe))
        .collect();
    assert_eq!(blocks[0], "text:   ação\n");
    assert_eq!(blocks[1], "agent:     código");
    assert_eq!(blocks[2], "thought:   pensar\n");
    assert_eq!(blocks[4], "agent: texto após a tool");
}

#[test]
fn the_keys_of_the_segments_do_not_depend_on_where_the_text_lands() {
    let keys = |delta: &Delta| -> Vec<String> {
        convert::turns(
            &parsed(&delta_data(delta, ("p", "m"))),
            Timestamp::from_millis(1),
        )
        .turns
        .iter()
        .flat_map(|turn| turn.segments.iter().map(|segment| segment.key.clone()))
        .collect()
    };
    let prefix = "texto que o Delta pôs antes ";
    let mut edited = main_thread();
    edited.buffer.insert_str(0, prefix);
    for segment in &mut edited.segments {
        shift(segment, prefix.len() as u64);
    }

    let original = keys(&main_thread());

    assert_eq!(original, keys(&edited));
    let unique: std::collections::BTreeSet<&String> = original.iter().collect();
    assert_eq!(unique.len(), original.len());
}

#[test]
fn a_tool_without_a_status_or_a_json_input_and_a_thread_without_a_model() {
    let mut delta = Delta::new();
    delta
        .user("Rode", T0)
        .turn(T0, None, "ag1")
        .tool("", "ls -la", "", "Canceled");
    let data = parsed(&delta.data(&json!({})));

    let converted = convert::turns(&data, Timestamp::from_millis(1));

    let turn = &converted.turns[0];
    assert_eq!(turn.model, ModelRef::new("delta", "unknown"));
    assert_eq!(turn.state, TurnState::Cancelled);
    let tool = describe(&turn.segments[2].content[0]);
    assert!(
        tool.ends_with("Some(\"read_file\") Cancelled in=\"ls -la\" out=\"\""),
        "{tool}"
    );
    assert!(tool.starts_with("tool ToolUse:"), "{tool}");
}

#[test]
fn the_model_of_the_turn_comes_from_its_actor_when_the_delta_kept_it() {
    let mut delta = Delta::new();
    delta
        .user("Oi", T0)
        .turn(T0, Some(T0), "ag9")
        .prose("Olá")
        .turn(T0 + 10, Some(T0 + 20), "ag1")
        .prose("Resposta autônoma");
    let data = parsed(&delta.data(&json!({
        "model": {"provider": "zed.dev", "model": "gpt-5.6-sol"},
        "agent_actors": [{
            "key": {"$variant": "Actor", "$value": "ag9"},
            "value": {"model": {"provider": "lmstudio", "model": "inkling"}, "identity": null}
        }]
    })));

    let converted = convert::turns(&data, Timestamp::from_millis(1));

    assert_eq!(
        converted.turns[0].model,
        ModelRef::new("lmstudio", "inkling")
    );
    assert_eq!(
        converted.turns[1].model,
        ModelRef::new("zed.dev", "gpt-5.6-sol")
    );
    assert_eq!(
        converted.turns[1].started_at,
        Timestamp::from_millis(T0 + 10)
    );
}

async fn imported(env: &Env, main: &Value) -> ImportReport {
    let cli = FakeCli::new(responses(main));
    import(
        &env.runtime,
        &export(&cli).unwrap(),
        import_target(env).await,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
}

async fn import_target(env: &Env) -> Target {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    Target {
        checkout: opened.opened.checkout.id,
        primary: None,
    }
}

fn status_of<'a>(report: &'a ImportReport, id: &str) -> &'a ImportStatus {
    &report
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .unwrap()
        .status
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_writes_the_delta_and_acp_threads_and_skips_the_empty_one() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut main = delta_data(&main_thread(), ("zed.dev", "gpt-5.6-sol"));
    main["comment_set"] = json!({"comments": [{"key": "one"}, {"key": "two"}]});

    let report = imported(&env, &main).await;

    let ImportStatus::Imported(created) = status_of(&report, "th-main") else {
        panic!("a thread do Delta entra: {report:?}");
    };
    assert_eq!((created.turns, created.segments), (2, 7));
    let ImportStatus::Imported(acp) = status_of(&report, "th-acp") else {
        panic!("a thread do Claude Agent entra: {report:?}");
    };
    assert_eq!((acp.turns, acp.segments), (2, 4));
    assert_eq!(
        status_of(&report, "th-empty"),
        &ImportStatus::Skipped(Skipped::Export(SkipReason::Empty))
    );
    let transcript = env.runtime.transcript(created.thread).await.unwrap();
    assert_eq!(transcript.thread.title.as_deref(), Some("Main"));
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(
        transcript.turns[0].turn.model,
        ModelRef::new("zed.dev", "gpt-5.6-sol")
    );
    let roles: Vec<Role> = transcript.turns[0]
        .messages
        .iter()
        .map(|message| message.role)
        .collect();
    assert_eq!(roles, [Role::User, Role::Assistant]);
    let db = env.other_connection();
    let tags = db.tags_for_thread(created.thread).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].name, TAG);
    let metadata = db.thread_metadata(created.thread).unwrap().unwrap();
    assert_eq!(metadata.summary, "A pessoa pede para ler o main.");
    assert_eq!(metadata.keywords, ["main"]);
    let entry = report
        .entries
        .iter()
        .find(|entry| entry.id == "th-main")
        .unwrap();
    assert_eq!(
        entry.left_out.segments,
        BTreeMap::from([("Notice".to_owned(), 1)])
    );
    assert_eq!(
        entry.left_out.comments,
        CommentsLeft {
            unreadable: 2,
            ..CommentsLeft::default()
        }
    );
    let totals = report.totals();
    assert_eq!(
        (
            totals.imported,
            totals.skipped,
            totals.turns,
            totals.segments
        ),
        (2, 1, 4, 11)
    );
    let lines = report.json_lines();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["status"], "imported");
    assert_eq!(lines[0]["title"], "Main");
    assert_eq!(lines[0]["trama_thread"], created.thread.to_string());
    assert_eq!(lines[0]["left_out"]["segments"]["Notice"], 1);
    assert_eq!(lines[0]["acp"], Value::Null);
    assert_eq!(lines[1]["status"], "imported");
    assert_eq!(lines[1]["acp"]["trama_agent"], "claude-agent");
    assert_eq!(lines[2]["reason"], "empty");
    assert_eq!(lines[3]["totals"]["imported"], 2);
    assert_eq!(lines[3]["totals"]["left_out"]["segments"]["Notice"], 1);
    assert_eq!(lines[3]["dry_run"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_import_changes_nothing_and_the_tag_is_made_once() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let main = delta_data(&main_thread(), ("zed.dev", "gpt-5.6-sol"));
    let first = imported(&env, &main).await;
    let thread = match status_of(&first, "th-main") {
        ImportStatus::Imported(created) => created.thread,
        other => panic!("{other:?}"),
    };
    let before = env.runtime.transcript(thread).await.unwrap();

    let second = imported(&env, &main).await;

    assert_eq!(
        status_of(&second, "th-main"),
        &ImportStatus::Unchanged(thread)
    );
    assert_eq!(env.runtime.transcript(thread).await.unwrap(), before);
    let db = env.other_connection();
    let tags = db.tags().unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(second.json_lines()[0]["status"], "unchanged");
    assert_eq!(second.totals().unchanged, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_grew_receives_only_the_new_segments() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    imported(
        &env,
        &delta_data(&main_thread(), ("zed.dev", "gpt-5.6-sol")),
    )
    .await;

    let report = imported(
        &env,
        &delta_data(&grown_thread(), ("zed.dev", "gpt-5.6-new")),
    )
    .await;

    let ImportStatus::Updated(updated) = status_of(&report, "th-main") else {
        panic!("a thread que cresceu é atualizada: {report:?}");
    };
    assert_eq!((updated.turns, updated.segments), (0, 3));
    let transcript = env.runtime.transcript(updated.thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 2);
    let turn = &transcript.turns[1].turn;
    assert_eq!(
        turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(turn.finished_at, Some(Timestamp::from_millis(T0 + 25_000)));
    assert_eq!(turn.model, ModelRef::new("zed.dev", "gpt-5.6-new"));
    let added: Vec<String> = transcript.turns[1]
        .messages
        .iter()
        .flat_map(|message| message.content.iter().map(describe))
        .collect();
    assert_eq!(
        added,
        [
            "text: E o teste?".to_owned(),
            "tool call-2 Some(\"read_file\") Failed in=null out=\"sem teste\"".to_owned(),
            "agent: Não há teste.".to_owned(),
        ]
    );
    assert_eq!(report.json_lines()[0]["status"], "updated");
}

#[tokio::test(flavor = "multi_thread")]
async fn reimport_appends_only_the_suffix_of_a_known_assistant_span() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut partial = Delta::new();
    partial
        .user("Oi", T0)
        .turn(T0 + 10, None, "ag1")
        .prose("Olá");
    imported(&env, &delta_data(&partial, ("zed.dev", "example"))).await;

    let mut completed = Delta::new();
    completed
        .user("Oi", T0)
        .turn(T0 + 10, Some(T0 + 20), "ag1")
        .prose("Olá de novo");
    let completed = delta_data(&completed, ("zed.dev", "example"));
    let report = imported(&env, &completed).await;
    let ImportStatus::Updated(update) = status_of(&report, "th-main") else {
        panic!("a resposta cresceu: {report:?}");
    };
    let transcript = env.runtime.transcript(update.thread).await.unwrap();
    let record = &transcript.turns[0];
    assert_eq!(
        record.turn.finished_at,
        Some(Timestamp::from_millis(T0 + 20))
    );
    let blocks: Vec<_> = record
        .messages
        .iter()
        .flat_map(|message| message.content.iter().map(describe))
        .collect();
    assert_eq!(blocks, ["text: Oi", "agent: Olá", "agent:  de novo"]);
    assert_eq!(
        status_of(&imported(&env, &completed).await, "th-main"),
        &ImportStatus::Unchanged(update.thread)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn draft_only_threads_stay_out_and_an_interrupted_import_writes_nothing() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let draft = json!({
        "key": anchor(2, "Left"),
        "value": {"$variant": "ComposerDraft", "$value": {"enclosure": {
            "storage_start": anchor(0, "Left"), "content_end": anchor(12, "Right")
        }}}
    });
    let data = thread_data("\n\nRascunho!!\n", &[draft], &json!({}));
    let mut fixture = responses(&data);
    fixture.insert(
        "thread show th-main --format full".to_owned(),
        CliOutput::Success(show_full("th-main", "Draft", 0, 0).to_string()),
    );
    let exported = export(&FakeCli::new(fixture)).unwrap();
    assert_eq!(
        Report::of(&exported).entries[0].outcome,
        Outcome::Skip(SkipReason::Empty)
    );
    let target = import_target(&env).await;
    let cancel = CancellationToken::new();
    let report = import(&env.runtime, &exported, target, &cancel)
        .await
        .unwrap();
    let lines = report.json_lines();
    assert_eq!(lines[0]["reason"], "empty");
    assert_eq!(lines[0]["left_out"]["segments"]["ComposerDraft"], 1);

    let valid = delta_data(&main_thread(), ("zed.dev", "example"));
    let exported = export(&FakeCli::new(responses(&valid))).unwrap();
    cancel.cancel();
    assert!(matches!(
        import(&env.runtime, &exported, target, &cancel).await,
        Err(DeltaImportError::Cancelled)
    ));
    assert_eq!(
        env.other_connection()
            .imported_thread("delta", "th-main")
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_thread_continues_on_its_model_when_a_provider_has_it_and_else_on_the_default() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let model_of = async |model: (&str, &str)| {
        let report = imported(&env, &delta_data(&main_thread(), model)).await;
        let thread = match status_of(&report, "th-main") {
            ImportStatus::Imported(created) => created.thread,
            other => panic!("{other:?}"),
        };
        let workspace = env
            .runtime
            .transcript(thread)
            .await
            .unwrap()
            .thread
            .workspace_id;
        let chosen = env
            .runtime
            .choose_model(workspace, Some(thread), None)
            .await
            .unwrap();
        env.runtime.delete_thread(thread).await.unwrap();
        (chosen.spec.to_string(), chosen.source)
    };

    let kept = model_of(("zed.dev", "claude-opus-5-5")).await;
    let missing = model_of(("custom-kimi", "kimi-for-coding")).await;

    assert_eq!(
        kept,
        ("anthropic/claude-opus-5-5".to_owned(), ModelSource::Thread)
    );
    assert_eq!(
        missing,
        ("anthropic/claude-opus-5-5".to_owned(), ModelSource::Default)
    );
}
