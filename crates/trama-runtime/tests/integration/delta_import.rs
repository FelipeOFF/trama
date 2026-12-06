//! A prévia da importação do Delta (#191): os formatos do CLI, o relatório com o que entra e o que
//! fica de fora (L129), a recusa com o Delta aberto e o perfil do sandbox (L132), sobre o Delta
//! falso de `common::delta`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use trama_runtime::Settings;
use trama_runtime::delta_import::formats::{
    AgentMessageKind, Harness, ListPage, ModelRef, RelatedThreadId, SegmentValue, ShowOutput, Tag,
    ThreadData, ThreadTree, TimelineId,
};
use trama_runtime::delta_import::{
    AcpAgent, CliOutput, CommentsLeft, DATA_DIR_SETTING, DeltaImportError, DeltaImportSettings,
    EXECUTABLE_SETTING, ImagesLeft, LEFT_OUT, LeftOutOfThread, Outcome, ProcessInfo, Report,
    SANDBOX_PROFILE, SkipReason, ThreadPreview, TramaAgent, export, open_on, processes_from_file,
    running_processes, serving,
};

use crate::common::delta::{
    FakeCli, IPC_FAILURE, UNLOADABLE, assistant_turn, responses, segment, show_full, thinking,
    thread_data, tool_use, tree, user,
};

#[test]
fn thread_data_reads_every_variant_the_spike_counted() {
    let messages = [
        user(0, 1_764_000_000_000),
        assistant_turn(6),
        thinking(7),
        tool_use(30, "Succeeded", Value::Null),
        segment(
            40,
            "AgentMessage",
            json!({"kind": {"$variant": "Completion"}, "sender_thread_id": "th-2", "sender_title": "Filha", "message_id": "m1"}),
        ),
        segment(
            41,
            "SessionMessage",
            json!({"direction": {"$variant": "Sent"}, "peer_thread_id": "th-3", "peer_title": "Par"}),
        ),
        segment(42, "ExternalEdits", json!({"highlight_blocks": []})),
        segment(
            43,
            "Notice",
            json!({"source": {"$variant": "Turn", "$value": 1}}),
        ),
        segment(44, "InteractiveShell", json!({"id": "sh-1"})),
        segment(45, "HarnessNotice", json!({"notice_id": "n1"})),
        segment(46, "ComposerDraft", json!({"author_name": "Pessoa"})),
        segment(47, "WorktreesUpdated", json!({"worktree_names": []})),
        json!({"key": {"$resolved_offset": 48}, "value": {"$variant": "SomethingNew"}}),
    ];
    let json = thread_data("transcript", &messages, &json!({"turn_summaries": null}));

    let data: ThreadData = serde_json::from_value(json).unwrap();

    let counts = data.segment_counts();
    let counts: Vec<(&str, usize)> = counts
        .iter()
        .map(|(name, count)| (name.as_str(), *count))
        .collect();
    assert_eq!(
        counts,
        [
            ("AgentMessage", 1),
            ("AssistantTurn", 1),
            ("ComposerDraft", 1),
            ("ExternalEdits", 1),
            ("HarnessNotice", 1),
            ("InteractiveShell", 1),
            ("Notice", 1),
            ("SessionMessage", 1),
            ("SomethingNew", 1),
            ("Thinking", 1),
            ("ToolUse", 1),
            ("User", 1),
            ("WorktreesUpdated", 1),
        ]
    );
    assert_eq!(data.messages[0].key.resolved_offset, Some(0));
    let SegmentValue::User(user) = &data.messages[0].value else {
        panic!("o primeiro segmento não é da pessoa");
    };
    assert_eq!(user.author_name.as_deref(), Some("Pessoa"));
    assert_eq!(user.created_at, Some(1_764_000_000_000));
    let SegmentValue::AssistantTurn(turn) = &data.messages[1].value else {
        panic!("o segundo segmento não é um turno");
    };
    assert_eq!(turn.completed_at, Some(1_764_000_009_000));
    let SegmentValue::Thinking(thinking) = &data.messages[2].value else {
        panic!("o terceiro segmento não é thinking");
    };
    assert_eq!(
        thinking.title_end.as_ref().unwrap().resolved_offset,
        Some(15)
    );
    assert_eq!(
        thinking.content_end.as_ref().unwrap().resolved_offset,
        Some(27)
    );
    assert_eq!(thinking.signature.as_deref(), Some("sig-1"));
    let SegmentValue::ToolUse(tool) = &data.messages[3].value else {
        panic!("o quarto segmento não é tool");
    };
    assert_eq!(
        (tool.id.as_str(), tool.name.as_str(), tool.input.as_str()),
        ("call-1", "read_file", "{\"path\":\"src/main.rs\"}")
    );
    assert_eq!(tool.output.as_deref(), Some("fn main() {}"));
    assert_eq!(tool.status, Some(Tag("Succeeded".to_owned())));
    assert!(data.turn_summaries.is_empty());
    assert_eq!(data.token_usage.unwrap().input_tokens, 120);
}

#[test]
fn thread_data_reads_the_structured_thread_ids_from_the_spike() {
    let actor = json!({"$variant": "User", "$value": "actor-1"});
    let history =
        |id| json!({"history_id": id, "timeline_id": {"timestamp": 42, "actor_id": actor}});
    let segments = [
        segment(
            0,
            "AgentMessage",
            json!({
                "kind": {"$variant": "Completion"},
                "sender_thread_id": history("history-2")
            }),
        ),
        segment(
            1,
            "SessionMessage",
            json!({
                "direction": {"$variant": "Sent"},
                "peer_thread_id": history("history-3")
            }),
        ),
    ];
    let data: ThreadData = serde_json::from_value(thread_data(
        "transcript",
        &segments,
        &json!({"parent": {"thread_id": history("history-1"), "agent_spawned": true}}),
    ))
    .unwrap();
    let expected = |id: &str| {
        Some(RelatedThreadId::History {
            history_id: id.to_owned(),
            timeline_id: TimelineId {
                timestamp: 42,
                actor_id: actor.clone(),
            },
        })
    };
    let SegmentValue::AgentMessage(message) = &data.messages[0].value else {
        panic!("o primeiro segmento não é mensagem de agente");
    };
    assert_eq!(
        message.kind,
        Some(AgentMessageKind {
            name: "Completion".to_owned(),
            status: None,
        })
    );
    assert_eq!(message.sender_thread_id, expected("history-2"));
    let SegmentValue::SessionMessage(session) = &data.messages[1].value else {
        panic!("o segundo segmento não é mensagem de sessão");
    };
    assert_eq!(session.direction, Some(Tag("Sent".to_owned())));
    assert_eq!(session.peer_thread_id, expected("history-3"));
    assert_eq!(data.parent.unwrap().thread_id, expected("history-1"));
}

#[test]
fn a_known_variant_with_a_field_of_another_type_is_an_error() {
    let messages = [segment(0, "ToolUse", json!({"id": 7}))];

    let result = serde_json::from_value::<ThreadData>(thread_data("x", &messages, &json!({})));

    assert!(result.is_err());
}

#[test]
fn the_harness_comes_from_the_selection_or_from_the_actors() {
    let harness = |extra: Value| {
        serde_json::from_value::<ThreadData>(thread_data("x", &[], &extra))
            .unwrap()
            .harness()
    };
    let acp = |id: &str| Harness::Acp {
        agent_id: Some(id.to_owned()),
    };

    assert_eq!(harness(json!({})), Harness::Delta);
    assert_eq!(
        harness(json!({"harness_selection": "Delta"})),
        Harness::Delta
    );
    assert_eq!(
        harness(
            json!({"harness_selection": {"$variant": "Acp", "$value": {"agent_id": "claude-acp"}}})
        ),
        acp("claude-acp")
    );
    assert_eq!(
        harness(json!({"harness_selection": {"Acp": {"agent_id": "gemini"}}})),
        acp("gemini")
    );
    assert_eq!(
        harness(json!({"harness_selection": {"$variant": "Acp"}})),
        Harness::Acp { agent_id: None }
    );
    assert_eq!(harness(json!({"harness_selection": 3})), Harness::Delta);
    let actor = |identity: Value| json!({"key": "a", "value": {"identity": identity}});
    assert_eq!(
        harness(json!({"agent_actors": [
            actor(json!({"$variant": "Delta", "$value": {"model": {}}})),
            actor(json!({"$variant": "Acp", "$value": {"agent_id": "claude-acp"}}))
        ]})),
        acp("claude-acp")
    );
}

#[test]
fn the_model_and_the_images_have_fallbacks() {
    let data =
        |extra: Value| serde_json::from_value::<ThreadData>(thread_data("x", &[], &extra)).unwrap();
    let kimi = ModelRef {
        provider: "custom".to_owned(),
        model: "kimi".to_owned(),
    };

    let from_actor = data(json!({"agent_actors": [
        {"key": "a", "value": {"model": null}},
        {"key": "b", "value": {"model": {"provider": "custom", "model": "kimi"}}}
    ]}));
    assert_eq!(from_actor.model(), Some(kimi));
    assert_eq!(data(json!({})).model(), None);
    assert_eq!(
        data(json!({"image_blobs": {"delta-img://1": "aa", "delta-img://2": "bb"}})).image_count(),
        2
    );
    assert_eq!(data(json!({"images": ["a"]})).image_count(), 1);
    assert_eq!(data(json!({"image_blobs": "?"})).image_count(), 0);
}

#[test]
fn list_tree_and_show_read_their_shapes() {
    let array: ListPage =
        serde_json::from_value(json!([{"id": "a", "name": null, "keywords": null}])).unwrap();
    let (threads, next) = array.into_parts();
    assert_eq!((threads.len(), next), (1, None));
    assert_eq!(threads[0].title(), "(sem título)");
    let page: ListPage = serde_json::from_value(json!({
        "threads": [{"id": "b", "name": " ", "generated_title": "Gerado", "archived": true}],
        "next_cursor": 2
    }))
    .unwrap();
    let (threads, next) = page.into_parts();
    assert_eq!(threads[0].title(), "Gerado");
    assert!(threads[0].archived);
    assert_eq!(next.as_deref(), Some("2"));
    let last: ListPage =
        serde_json::from_value(json!({"threads": null, "next_cursor": ""})).unwrap();
    assert_eq!(last.into_parts(), (Vec::new(), None));
    assert!(serde_json::from_value::<ListPage>(json!({"error": "NoActiveDatabase"})).is_err());
    assert!(serde_json::from_value::<ListPage>(json!({"threads": [], "next_cursor": {}})).is_err());

    let tree: ThreadTree = serde_json::from_value(tree("r", &[("c", "plain", true)])).unwrap();
    assert_eq!(tree.root_id, "r");
    assert_eq!(tree.threads[0].parent_id.as_deref(), Some("r"));
    assert!(tree.threads[0].agent_spawned);
    assert_eq!(tree.next_cursor(), None);

    let show: ShowOutput = serde_json::from_value(show_full("s", "Show", 3, 2)).unwrap();
    let show = show.into_thread("s").unwrap();
    assert_eq!(show.messages.len(), 3);
    assert_eq!(show.messages[1].role, "assistant");
    assert_eq!(
        show.messages[0].created_at_utc.as_deref(),
        Some("2026-11-30T12:00:00.000Z")
    );
    assert_eq!(show.comments.len(), 2);
    let one: ShowOutput = serde_json::from_value(json!({"id": "x", "messages": []})).unwrap();
    assert!(one.into_thread("y").is_none());
    let one: ShowOutput = serde_json::from_value(json!({"id": "x"})).unwrap();
    assert_eq!(one.into_thread("x").unwrap().id, "x");
    let many: ShowOutput = serde_json::from_value(json!([{"id": "a"}, {"id": "b"}])).unwrap();
    assert_eq!(many.into_thread("b").unwrap().id, "b");
}

fn preview(messages: usize, harness: Harness) -> ThreadPreview {
    ThreadPreview {
        messages,
        harness,
        agent: None,
        model: None,
        images: 0,
        comments: 0,
        left_out: LeftOutOfThread::default(),
        parent: None,
        agent_spawned: false,
        segments: BTreeMap::new(),
    }
}

/// O que entraria de `th-child`, o subagente de `th-root` no `claude-acp`: uma thread do Claude
/// Agent.
fn child_preview() -> ThreadPreview {
    ThreadPreview {
        agent: Some(AcpAgent {
            agent_id: Some("claude-acp".to_owned()),
            trama: Some(TramaAgent {
                provider: "claude-agent".to_owned(),
                name: "Claude Agent".to_owned(),
            }),
            read_only: None,
        }),
        model: Some(trama_runtime::delta_import::formats::ModelRef {
            provider: "claude-agent".to_owned(),
            model: "default".to_owned(),
        }),
        parent: Some("th-root".to_owned()),
        agent_spawned: true,
        segments: [("AssistantTurn", 1), ("ToolUse", 1), ("User", 1)]
            .into_iter()
            .map(|(name, count)| (name.to_owned(), count))
            .collect(),
        ..preview(
            2,
            Harness::Acp {
                agent_id: Some("claude-acp".to_owned()),
            },
        )
    }
}

#[test]
fn the_report_says_what_enters_and_what_stays_out_with_the_reason() {
    let cli = FakeCli::new(responses());

    let report = Report::of(&export(&cli).unwrap());

    let outcomes: Vec<(&str, &str, bool, &Outcome)> = report
        .entries
        .iter()
        .map(|entry| {
            (
                entry.id.as_str(),
                entry.title.as_str(),
                entry.archived,
                &entry.outcome,
            )
        })
        .collect();
    let root = ThreadPreview {
        model: Some(ModelRef {
            provider: "custom-kimi".to_owned(),
            model: "kimi-for-coding".to_owned(),
        }),
        left_out: LeftOutOfThread {
            images: ImagesLeft {
                missing: 2,
                ..ImagesLeft::default()
            },
            comments: CommentsLeft {
                unreadable: 1,
                ..CommentsLeft::default()
            },
            ..LeftOutOfThread::default()
        },
        segments: [
            ("AssistantTurn", 1),
            ("Thinking", 1),
            ("ToolUse", 1),
            ("User", 1),
        ]
        .into_iter()
        .map(|(name, count)| (name.to_owned(), count))
        .collect(),
        ..preview(2, Harness::Delta)
    };
    let fork = ThreadPreview {
        parent: Some("th-root".to_owned()),
        segments: std::iter::once(("User".to_owned(), 1)).collect(),
        ..preview(1, Harness::Delta)
    };
    let child = child_preview();
    assert_eq!(
        outcomes,
        [
            ("th-root", "Raiz", false, &Outcome::Import(Box::new(root))),
            (
                "th-child",
                "(sem título)",
                false,
                &Outcome::Import(Box::new(child))
            ),
            ("th-fork", "Fork", true, &Outcome::Import(Box::new(fork))),
            (
                "th-empty",
                "Vazia",
                false,
                &Outcome::Skip(SkipReason::Empty)
            ),
            (
                "th-broken",
                "Quebrada",
                false,
                &Outcome::Skip(SkipReason::Unloadable(UNLOADABLE.to_owned()))
            ),
            (
                "th-odd",
                "Estranha",
                false,
                &Outcome::Skip(SkipReason::Failed(IPC_FAILURE.to_owned()))
            ),
        ]
    );
    let totals = report.totals();
    assert_eq!(
        (
            totals.threads,
            totals.import,
            totals.skip,
            totals.empty,
            totals.unloadable,
            totals.failed
        ),
        (6, 3, 3, 1, 1, 1)
    );
    assert_eq!((totals.messages, totals.images, totals.comments), (5, 0, 0));
}

#[test]
fn only_a_thread_with_content_is_read_beyond_data() {
    let cli = FakeCli::new(responses());

    export(&cli).unwrap();

    let calls = cli.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.contains("th-root"))
            .collect::<Vec<_>>(),
        [
            "thread data th-root --json",
            "thread show th-root --format full",
            "thread tree th-root --json",
        ]
    );
    for id in ["th-empty", "th-broken"] {
        assert_eq!(
            calls.iter().filter(|call| call.contains(id)).count(),
            1,
            "{id}: {calls:?}"
        );
    }
    assert!(calls.iter().all(|call| !call.contains("--subagents")));
    assert!(calls.iter().all(|call| !call.contains("messages")));
}

#[test]
fn the_json_report_has_one_line_per_thread_and_one_with_the_totals() {
    let report = Report::of(&export(&FakeCli::new(responses())).unwrap());

    let lines = report.json_lines();

    assert_eq!(lines.len(), 7);
    assert_eq!(
        lines[0],
        json!({
            "thread": "th-root", "title": "Raiz", "archived": false, "status": "import",
            "messages": 2, "agent": "Delta", "agent_id": null,
            "model": {"provider": "custom-kimi", "model": "kimi-for-coding"},
            "images": 0, "comments": 0, "parent": null, "agent_spawned": false,
            "left_out": {
                "segments": {},
                "segment_reasons": {},
                "images": {
                    "total": 2, "missing": 2, "unsupported": 0, "outside_user_message": {},
                    "unreferenced": 0, "unwritten": 0
                },
                "comments": {
                    "total": 1, "file": 0, "unresolved": 0, "in_reply": 0, "undelivered": 0,
                    "unreadable": 1
                },
                "unlinked": null
            },
            "segments": {"AssistantTurn": 1, "Thinking": 1, "ToolUse": 1, "User": 1},
            "acp": null
        })
    );
    assert_eq!(lines[1]["status"], "import");
    assert_eq!(lines[1]["agent_id"], "claude-acp");
    assert_eq!(
        lines[1]["acp"],
        json!({"delta_agent": "claude-acp", "trama_agent": "claude-agent", "read_only": null})
    );
    assert_eq!(
        lines[3],
        json!({
            "thread": "th-empty", "title": "Vazia", "archived": false, "status": "skip",
            "reason": "empty", "detail": "thread vazia, sem mensagens"
        })
    );
    assert_eq!(lines[4]["reason"], "unloadable");
    assert_eq!(
        lines[4]["detail"],
        format!("o Delta não carrega a thread: {UNLOADABLE}")
    );
    assert_eq!(lines[5]["reason"], "failed");
    assert_eq!(
        lines[5]["detail"],
        format!("o Delta não leu a thread: {IPC_FAILURE}")
    );
    assert_eq!(
        lines[6]["totals"],
        json!({
            "threads": 6, "import": 3, "skip": 3, "empty": 1, "unloadable": 1, "failed": 1,
            "messages": 5, "images": 0, "comments": 0
        })
    );
    assert_eq!(lines[6]["images_error"], Value::Null);
    assert_eq!(lines[6]["dry_run"], true);
    let left_out: Vec<&str> = lines[6]["not_imported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["what"].as_str().unwrap())
        .collect();
    assert_eq!(
        left_out,
        [
            "uso e custo",
            "colaboradores e share",
            "versões de worktree",
            "notas de código",
            "timelines e reverts",
            "segredos redigidos",
            "drafts"
        ]
    );
    assert_eq!(LEFT_OUT.len(), 7);
}

#[test]
fn a_failed_list_stops_the_export() {
    let mut responses = responses();
    responses.insert(
        "thread list --json".to_owned(),
        CliOutput::Failure("Error: NoActiveDatabase".to_owned()),
    );

    let error = export(&FakeCli::new(responses)).unwrap_err();

    assert!(
        matches!(&error, DeltaImportError::List { message } if message == "Error: NoActiveDatabase"),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "o Delta não listou as threads: Error: NoActiveDatabase"
    );
}

#[test]
fn an_unknown_format_leaves_the_thread_out_with_the_reason() {
    let mut responses = responses();
    responses.insert(
        "thread list --json".to_owned(),
        CliOutput::Success(json!([{"id": "th-root"}]).to_string()),
    );
    responses.insert(
        "thread tree th-root --json".to_owned(),
        CliOutput::Success("{\"root_id\": 1}".to_owned()),
    );

    let report = Report::of(&export(&FakeCli::new(responses)).unwrap());

    let Outcome::Skip(SkipReason::Failed(message)) = &report.entries[0].outcome else {
        panic!("{:?}", report.entries[0].outcome);
    };
    assert!(
        message.starts_with(
            "a saída de `delta thread tree th-root --json` não está no formato esperado"
        ),
        "{message}"
    );
    let mut list = BTreeMap::new();
    list.insert(
        "thread list --json".to_owned(),
        CliOutput::Success("[".to_owned()),
    );
    assert!(matches!(
        export(&FakeCli::new(list)),
        Err(DeltaImportError::List { .. })
    ));
}

#[test]
fn the_tree_follows_the_cursor_until_the_last_page() {
    let mut responses = responses();
    let mut first = tree("th-root", &[("th-child", "plain", true)]);
    first["next_cursor"] = json!(5);
    responses.insert(
        "thread tree th-root --json".to_owned(),
        CliOutput::Success(first.to_string()),
    );
    let second = tree("th-root", &[("th-fork", "fork", false)]);
    responses.insert(
        "thread tree th-root --json --cursor 5".to_owned(),
        CliOutput::Success(second.to_string()),
    );
    let cli = FakeCli::new(responses);

    let export = export(&cli).unwrap();

    assert_eq!(export.threads.len(), 6);
    let content = export.threads[0].content.as_ref().unwrap();
    assert_eq!(content.tree.len(), 2);
    assert_eq!(
        cli.calls()
            .iter()
            .filter(|call| call.starts_with("thread list"))
            .count(),
        1
    );
    assert!(
        cli.calls()
            .iter()
            .all(|call| !call.contains("--format comments")),
        "o show --format comments do Delta real não imprime JSON"
    );
}

#[test]
fn cyclic_cursors_fail_instead_of_returning_a_partial_report() {
    let mut replies = responses();
    for (args, cursor) in [
        ("thread list --json", "A"),
        ("thread list --json --cursor A", "B"),
        ("thread list --json --cursor B", "A"),
    ] {
        replies.insert(
            args.to_owned(),
            CliOutput::Success(
                json!({
                    "threads": [],
                    "next_cursor": cursor,
                })
                .to_string(),
            ),
        );
    }
    let cli = FakeCli::new(replies);
    let error = export(&cli).unwrap_err();
    assert!(
        matches!(error, DeltaImportError::List { message } if message.contains("repetiu o cursor"))
    );
    assert_eq!(cli.calls().len(), 3);

    let mut replies = responses();
    let mut page = tree("th-root", &[]);
    page["next_cursor"] = json!(5);
    for args in [
        "thread tree th-root --json",
        "thread tree th-root --json --cursor 5",
    ] {
        replies.insert(args.to_owned(), CliOutput::Success(page.to_string()));
    }
    let report = Report::of(&export(&FakeCli::new(replies)).unwrap());
    assert!(
        matches!(&report.entries[0].outcome, Outcome::Skip(SkipReason::Failed(message)) if message.contains("repetiu o cursor"))
    );
}

#[test]
fn show_must_return_the_requested_thread() {
    for output in [json!([]), show_full("th-other", "Outra", 2, 1)] {
        let mut replies = responses();
        replies.insert(
            "thread show th-root --format full".to_owned(),
            CliOutput::Success(output.to_string()),
        );
        let report = Report::of(&export(&FakeCli::new(replies)).unwrap());
        assert!(
            matches!(&report.entries[0].outcome, Outcome::Skip(SkipReason::Failed(message)) if message.contains("não contém a thread th-root"))
        );
    }
}

fn process(pid: u32, program: &str, args: &[&str]) -> ProcessInfo {
    ProcessInfo {
        pid,
        exe: None,
        cwd: None,
        cmd: std::iter::once(program)
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect(),
    }
}

const APP: &str = "/Applications/Delta.app/Contents/MacOS/delta-app";

#[test]
fn the_delta_app_with_a_window_blocks_unless_it_is_on_another_folder() {
    let root = Path::new("/dados/delta");

    assert_eq!(open_on(&[process(10, APP, &[])], root), Some(10));
    assert_eq!(
        open_on(&[process(11, APP, &["--database-dir", "/outra"])], root),
        None
    );
    assert_eq!(
        open_on(&[process(12, APP, &["--database-dir=/dados/delta"])], root),
        Some(12)
    );
    let bundled = ProcessInfo {
        exe: Some(PathBuf::from(
            "/Applications/Delta.app/Contents/MacOS/Delta",
        )),
        ..process(13, "Delta", &[])
    };
    assert_eq!(open_on(&[bundled], root), Some(13));
}

#[test]
fn a_relative_database_dir_is_resolved_from_the_apps_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Delta");
    std::fs::create_dir(&root).unwrap();
    let process = ProcessInfo {
        cwd: Some(dir.path().to_path_buf()),
        ..process(13, APP, &["--database-dir=Delta", "--no-window"])
    };
    assert_eq!(open_on(&[process], &root), Some(13));
}

#[test]
fn a_headless_delta_app_blocks_on_the_same_or_unknown_folder() {
    let root = Path::new("/dados/delta");
    let headless = |pid, dir: &str| {
        process(
            pid,
            "delta-app",
            &["--database-dir", dir, "--no-window", "--stdin-lease"],
        )
    };

    assert_eq!(open_on(&[headless(20, "/tmp/copia")], root), None);
    assert_eq!(
        open_on(&[process(21, "delta-app", &["--no-window"])], root),
        Some(21)
    );
    assert_eq!(
        open_on(
            &[
                headless(22, "/tmp/copia"),
                headless(23, "/dados/delta/user_a")
            ],
            root
        ),
        Some(23)
    );
}

#[test]
fn only_a_delta_app_can_block() {
    let root = Path::new("/dados/delta");
    let processes = [
        process(
            30,
            "/Applications/Delta.app/Contents/MacOS/delta",
            &["thread", "list"],
        ),
        process(31, "/usr/bin/vim", &["/dados/delta/settings.json"]),
        process(32, "/bin/zsh", &["--database-dir", "/dados/delta"]),
        ProcessInfo {
            pid: 33,
            exe: None,
            cmd: Vec::new(),
            cwd: None,
        },
        process(34, "delta-app", &["--database-dir"]),
    ];

    assert_eq!(open_on(&processes, root), Some(34));
    assert_eq!(open_on(&processes[..4], root), None);
}

#[test]
fn the_apps_serving_the_copy_are_the_ones_with_it_as_database_dir() {
    let copy = Path::new("/tmp/trama-delta-import-x/delta");
    let processes = [
        process(
            40,
            "delta-app",
            &[
                "--database-dir",
                "/tmp/trama-delta-import-x/delta",
                "--no-window",
            ],
        ),
        process(41, "delta-app", &["--database-dir", "/dados/delta"]),
        process(42, APP, &[]),
        process(
            43,
            "/bin/sh",
            &["--database-dir", "/tmp/trama-delta-import-x/delta"],
        ),
    ];

    assert_eq!(serving(&processes, copy), [40]);
}

#[test]
fn the_running_processes_include_this_one() {
    let processes = running_processes();

    let this = processes
        .iter()
        .find(|process| process.pid == std::process::id())
        .expect("o processo do teste não está na lista");
    assert!(this.exe.is_some() || !this.cmd.is_empty());
}

#[test]
fn the_sandbox_profile_denies_writing_on_the_root_except_the_locks_and_the_network() {
    assert_eq!(
        SANDBOX_PROFILE,
        "(version 1)\n\
         (allow default)\n\
         (deny file-write* (subpath (param \"ROOT\")))\n\
         (allow file-write* (subpath (param \"LOCKS\")))\n\
         (deny network-outbound (remote ip))\n"
    );
}

#[test]
fn the_settings_default_to_the_bundle_and_the_data_folder_in_the_home() {
    let home = Path::new("/Users/p");

    let defaults = DeltaImportSettings::from_settings(&Settings::default(), Some(home)).unwrap();
    assert_eq!(
        defaults,
        DeltaImportSettings {
            executable: PathBuf::from("/Applications/Delta.app/Contents/MacOS/delta"),
            data_dir: PathBuf::from("/Users/p/Library/Application Support/delta"),
        }
    );

    let settings = Settings::default()
        .with(EXECUTABLE_SETTING, json!("~/bin/delta"))
        .with(DATA_DIR_SETTING, json!("/dados/delta"));
    let given = DeltaImportSettings::from_settings(&settings, Some(home)).unwrap();
    assert_eq!(given.executable, PathBuf::from("/Users/p/bin/delta"));
    assert_eq!(given.data_dir, PathBuf::from("/dados/delta"));
    let without_home = DeltaImportSettings::from_settings(&Settings::default(), None).unwrap();
    assert_eq!(
        without_home.data_dir,
        PathBuf::from("~/Library/Application Support/delta")
    );
    let wrong = Settings::default().with(EXECUTABLE_SETTING, json!(3));
    assert!(DeltaImportSettings::from_settings(&wrong, Some(home)).is_err());
}

#[test]
fn the_processes_file_lists_the_processes_of_the_test() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("processos.json");
    std::fs::write(
        &file,
        json!([{"pid": 7, "exe": APP, "cmd": ["delta-app", "--no-window"]}, {"pid": 8}])
            .to_string(),
    )
    .unwrap();

    assert_eq!(
        processes_from_file(&file).unwrap(),
        [
            ProcessInfo {
                exe: Some(PathBuf::from(APP)),
                ..process(7, "delta-app", &["--no-window"])
            },
            ProcessInfo {
                pid: 8,
                exe: None,
                cmd: Vec::new(),
                cwd: None,
            }
        ]
    );
    std::fs::write(&file, "nada").unwrap();
    assert!(matches!(
        processes_from_file(&file),
        Err(DeltaImportError::ProcessList { .. })
    ));
    assert!(matches!(
        processes_from_file(&dir.path().join("sem-arquivo")),
        Err(DeltaImportError::ProcessList { .. })
    ));
}
