use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;
use trama_acp::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, PermissionAnswer, PermissionKind,
    PermissionOption, PermissionRequest, RequestId,
};
use trama_core::external::{ExternalEvent, Patch, TerminalPatch, ToolCallPatch};
use trama_core::{
    CompactionMethod, ContentBlock, FailureCategory, HookEvent, HookNotice, HookNoticeKind,
    MachineLoad, Message, MessageId, ModelRef, Role, RunnerId, SettingsChange, SettingsChangeScope,
    StopReason, ThreadId, Timestamp, TokenUsage, Turn, TurnId, TurnState,
};
use trama_db::{CheckoutThread, PostponeReason, SyncWarning, TurnRecord};
use trama_llm::CancellationToken;

use super::{Answer, WireEvent, answer};
use crate::ipc::Remote;
use crate::{
    ConfirmationPrompt, ElicitationPrompt, McpElicitationPrompt, PermissionPrompt, PersonRequest,
    TurnEvent,
};

fn turn(thread: ThreadId) -> Turn {
    Turn {
        id: TurnId::new(),
        thread_id: thread,
        index: 2,
        runner_id: RunnerId::new(),
        model: ModelRef::new("anthropic", "claude-opus-5-5"),
        state: TurnState::Failed {
            category: FailureCategory::PromptTooLong { tokens: Some(9) },
            message: "too long".to_owned(),
            resume_at: Some(Timestamp::from_millis(7)),
        },
        usage: Some(TokenUsage {
            input: 1,
            output: 2,
            ..TokenUsage::default()
        }),
        started_at: Timestamp::from_millis(1),
        finished_at: None,
    }
}

fn message(thread: ThreadId) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: thread,
        turn_id: TurnId::new(),
        seq: 0,
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: "From the queue".to_owned(),
        }],
        created_at: Timestamp::from_millis(3),
    }
}

fn permission() -> PermissionRequest {
    PermissionRequest {
        id: RequestId::Number(4),
        session_id: "session".into(),
        title: "Run cargo test?".to_owned(),
        description: None,
        subject: None,
        options: vec![PermissionOption {
            option_id: "allow".to_owned(),
            name: "Allow".to_owned(),
            kind: PermissionKind::AllowOnce,
        }],
    }
}

fn elicitation() -> ElicitationRequest {
    ElicitationRequest {
        id: RequestId::Text("ask".to_owned()),
        session_id: "session".into(),
        tool_call_id: None,
        message: "Your name?".to_owned(),
        mode: ElicitationMode::Form {
            schema: json!({ "type": "object" }),
        },
    }
}

/// Every plain event, as the turn sends it.
fn plain_events() -> Vec<TurnEvent> {
    let thread = ThreadId::new();
    let mut tool = ToolCallPatch::new("toolu_1");
    tool.title = Patch::Set("Read a file".to_owned());
    tool.kind = Patch::Cleared;
    vec![
        TurnEvent::Text {
            index: 0,
            text: "Hi".to_owned(),
        },
        TurnEvent::Thinking {
            index: 1,
            text: "Hmm".to_owned(),
        },
        TurnEvent::ToolStarted {
            id: "toolu_1".to_owned(),
            name: "read_file".to_owned(),
            summary: "a.txt".to_owned(),
        },
        TurnEvent::Retrying {
            attempt: 1,
            wait: Duration::from_millis(1500),
            category: FailureCategory::Overloaded,
            message: "busy".to_owned(),
        },
        TurnEvent::QueueRead {
            messages: vec![message(thread)],
        },
        TurnEvent::Waiting {
            resume_at: Timestamp::from_millis(10),
        },
        TurnEvent::Resumed,
        TurnEvent::RepeatedToolCall {
            name: "grep".to_owned(),
        },
        TurnEvent::ToolLoopStopped {
            name: "grep".to_owned(),
        },
        TurnEvent::Compacted {
            method: CompactionMethod::Anthropic,
        },
        TurnEvent::CompactionFailed {
            message: "no".to_owned(),
        },
        TurnEvent::JevFallback {
            message: "small".to_owned(),
        },
        TurnEvent::External(ExternalEvent::ToolCall(tool)),
        TurnEvent::External(ExternalEvent::Terminal(TerminalPatch::new("term"))),
        TurnEvent::ElicitationComplete {
            elicitation_id: "page".to_owned(),
        },
        TurnEvent::Withdrawn(RequestId::Number(5)),
        TurnEvent::ChildStarted {
            thread: ThreadId::new(),
            parent: thread,
            title: Some("Explorer".to_owned()),
        },
        TurnEvent::Child {
            thread: ThreadId::new(),
            event: ExternalEvent::Title(Some("Child".to_owned())),
        },
    ]
}

/// The plain events about the queue, the sync, the settings and the machine.
fn more_plain_events() -> Vec<TurnEvent> {
    let thread = ThreadId::new();
    vec![
        TurnEvent::NextTurn {
            ended: turn(thread),
            next: Box::new(TurnRecord {
                turn: Turn {
                    state: TurnState::Completed {
                        stop: StopReason::EndTurn,
                    },
                    ..turn(thread)
                },
                messages: vec![message(thread)],
                compactions: Vec::new(),
                images_not_sent: 0,
                tool_durations: std::collections::BTreeMap::new(),
                summary: None,
                bookmarks: Vec::new(),
            }),
        },
        TurnEvent::Synced {
            warnings: vec![SyncWarning::NotWritable {
                reason: "read-only".to_owned(),
            }],
        },
        TurnEvent::SyncFailed {
            message: "gone".to_owned(),
        },
        TurnEvent::Hook(HookNotice {
            event: HookEvent::PreToolUse,
            subject: Some("read_file".to_owned()),
            hook: "check.sh".to_owned(),
            kind: HookNoticeKind::Blocked,
            text: "no".to_owned(),
        }),
        TurnEvent::SettingsRejected {
            problems: vec!["model".to_owned()],
        },
        TurnEvent::SettingsChanged(SettingsChange {
            file: PathBuf::from("/settings.json"),
            scope: SettingsChangeScope::Instance,
            keys: Vec::new(),
            barred: false,
        }),
        TurnEvent::HooksLeftOut {
            problems: vec!["hook".to_owned()],
        },
        TurnEvent::McpServersLeftOut {
            problems: vec!["sse".to_owned()],
        },
        TurnEvent::SecretWithheld {
            warning: "token".to_owned(),
        },
        TurnEvent::EnvironmentNotice {
            notice: "branch".to_owned(),
        },
        TurnEvent::CheckoutThreads {
            threads: vec![CheckoutThread {
                thread,
                title: None,
                same_folder: true,
                remotes: vec!["box".to_owned()],
            }],
        },
        TurnEvent::MachineLoad(MachineLoad {
            resources: Vec::new(),
            turns_open: 1,
            cores: 8,
        }),
        TurnEvent::IsolationNotice {
            notice: "copied".to_owned(),
        },
    ]
}

fn remote(key: u64, answers: mpsc::UnboundedSender<(u64, Answer)>) -> Remote {
    Remote::new(key, answers, CancellationToken::new())
}

/// The event after the wire: its wire form, as JSON and back, rebuilt with `answers`.
fn across(event: TurnEvent, answers: &mpsc::UnboundedSender<(u64, Answer)>) -> TurnEvent {
    let wire = WireEvent::of(event, || 7, |_, _| {}).unwrap();
    let line = serde_json::to_string(&wire).unwrap();
    let back: WireEvent = serde_json::from_str(&line).unwrap();
    assert_eq!(back, wire);
    back.into_event(|key| remote(key, answers.clone()))
}

#[test]
fn a_tool_completion_stays_in_the_local_transcript_feed() {
    let event = TurnEvent::ToolFinished {
        id: "toolu_1".to_owned(),
        content: "notes".to_owned(),
        is_error: false,
        duration_ms: 18,
    };
    assert!(WireEvent::of(event, || 7, |_, _| {}).is_none());
}

#[test]
fn every_plain_event_crosses_the_wire_as_it_was() {
    let (answers, _) = mpsc::unbounded_channel();
    for event in plain_events().into_iter().chain(more_plain_events()) {
        assert_eq!(across(event.clone(), &answers), event);
    }
}

#[test]
fn a_postponed_path_crosses_the_wire_with_the_reason_the_person_reads() {
    let warning = SyncWarning::Postponed {
        checkout: trama_core::CheckoutId::new(),
        path: PathBuf::from("a.txt"),
        reason: PostponeReason::Changed,
    };
    let back: SyncWarning =
        serde_json::from_str(&serde_json::to_string(&warning).unwrap()).unwrap();
    let SyncWarning::Postponed { reason, .. } = back else {
        panic!("{back:?}");
    };
    assert_eq!(reason.to_string(), PostponeReason::Changed.to_string());
}

#[test]
fn a_request_crosses_the_wire_under_a_key_and_its_answer_comes_back_under_it() {
    let (to_app, _app) = mpsc::unbounded_channel();
    let (answers, mut answered) = mpsc::unbounded_channel();
    let (confirmation, _) = ConfirmationPrompt::new("merge_checkout", "Merge?".to_owned());
    let mcp = McpElicitationPrompt::remote(
        "fake".to_owned(),
        "Who?".to_owned(),
        ElicitationMode::Url {
            elicitation_id: "page".to_owned(),
            url: "https://example.invalid".to_owned(),
        },
        remote(1, to_app.clone()),
    );
    let requests = vec![
        TurnEvent::Permission(PermissionPrompt::remote(
            permission(),
            remote(1, to_app.clone()),
        )),
        TurnEvent::Elicitation(ElicitationPrompt::remote(elicitation(), remote(1, to_app))),
        TurnEvent::McpElicitation(mcp),
        TurnEvent::Confirmation(confirmation),
    ];
    for request in requests {
        let mut kept = None;
        let wire = WireEvent::of(
            request.clone(),
            || 7,
            |key, request| kept = Some((key, request)),
        )
        .unwrap();
        let line = serde_json::to_string(&wire).unwrap();
        let rebuilt = serde_json::from_str::<WireEvent>(&line)
            .unwrap()
            .into_event(|key| remote(key, answers.clone()));
        assert_eq!(rebuilt, request);
        let (key, _) = kept.expect("the request is kept under its key");
        assert_eq!(key, 7);
        let reply = match rebuilt {
            TurnEvent::Permission(prompt) => {
                assert!(prompt.is_pending());
                prompt
                    .answer(PermissionAnswer::Selected("allow".to_owned()))
                    .unwrap();
                assert!(!prompt.is_pending());
                assert!(prompt.answer(PermissionAnswer::Dismissed).is_err());
                Answer::Permission {
                    answer: PermissionAnswer::Selected("allow".to_owned()),
                }
            }
            TurnEvent::Elicitation(prompt) => {
                prompt.answer(ElicitationAnswer::Decline).unwrap();
                Answer::Elicitation {
                    answer: ElicitationAnswer::Decline,
                }
            }
            TurnEvent::McpElicitation(prompt) => {
                assert!(prompt.is_pending());
                assert!(prompt.answer(ElicitationAnswer::Cancel));
                assert!(!prompt.answer(ElicitationAnswer::Cancel));
                Answer::Elicitation {
                    answer: ElicitationAnswer::Cancel,
                }
            }
            TurnEvent::Confirmation(prompt) => {
                assert!(prompt.answer(true));
                Answer::Confirmation { allow: true }
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(answered.try_recv(), Ok((7, reply)));
    }
}

#[test]
fn a_rebuilt_request_dropped_without_an_answer_leaves_it_open_in_the_app() {
    let (answers, mut answered) = mpsc::unbounded_channel();
    let prompt = PermissionPrompt::remote(permission(), remote(3, answers.clone()));
    let confirmation = ConfirmationPrompt::remote(
        "merge_checkout".to_owned(),
        "Mesclar?".to_owned(),
        "Merge?".to_owned(),
        remote(4, answers),
    );
    assert_eq!(confirmation.question_in_english(), "Merge?");

    drop((prompt, confirmation));

    assert!(answered.try_recv().is_err());
}

#[test]
fn a_rebuilt_request_whose_app_is_gone_takes_no_answer() {
    let (answers, answered) = mpsc::unbounded_channel();
    drop(answered);
    let prompt = ElicitationPrompt::remote(elicitation(), remote(3, answers));

    assert!(prompt.answer(ElicitationAnswer::Cancel).is_err());
}

#[test]
fn the_app_answers_each_kept_request_by_the_answer_of_its_kind() {
    let (confirmation, mut allowed) =
        ConfirmationPrompt::new("merge_checkout", "Merge?".to_owned());
    let kept = PersonRequest::Confirmation(confirmation);

    assert!(!answer(
        &kept,
        Answer::Elicitation {
            answer: ElicitationAnswer::Decline
        }
    ));
    assert!(answer(&kept, Answer::Confirmation { allow: true }));
    assert_eq!(allowed.try_recv(), Ok(true));
    assert!(!answer(&kept, Answer::Confirmation { allow: false }));

    let (to_app, mut app) = mpsc::unbounded_channel();
    let kept = PersonRequest::Permission(Box::new(PermissionPrompt::remote(
        permission(),
        remote(9, to_app.clone()),
    )));
    assert!(answer(
        &kept,
        Answer::Permission {
            answer: PermissionAnswer::Dismissed
        }
    ));
    assert!(app.try_recv().is_ok());
    let kept = PersonRequest::Elicitation(Box::new(ElicitationPrompt::remote(
        elicitation(),
        remote(9, to_app.clone()),
    )));
    assert!(answer(
        &kept,
        Answer::Elicitation {
            answer: ElicitationAnswer::Cancel
        }
    ));
    let kept = PersonRequest::McpElicitation(McpElicitationPrompt::remote(
        "fake".to_owned(),
        "Who?".to_owned(),
        ElicitationMode::Form { schema: json!({}) },
        remote(9, to_app),
    ));
    assert!(answer(
        &kept,
        Answer::Elicitation {
            answer: ElicitationAnswer::Accept(None)
        }
    ));
}

#[test]
fn a_local_confirmation_dropped_without_an_answer_does_not_run_the_tool() {
    let (confirmation, mut allowed) =
        ConfirmationPrompt::new("merge_checkout", "Merge?".to_owned());
    assert!(confirmation.is_pending());

    drop(confirmation);

    assert_eq!(allowed.try_recv(), Ok(false));
}
