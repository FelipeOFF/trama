// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;
use trama_core::Redactions;
use trama_core::external::{
    Command, CompactionPatch, CompactionStatus, ConfigOption, ConfigValue, ExternalContent,
    ExternalEvent, MessageKind, Notice, NoticeSeverity, Patch, Plan, PlanContent, PlanEntry,
    PlanPriority, PlanStatus, SessionMessagePatch, SubagentPatch, TerminalExit, TerminalPatch,
    ToolCallPatch, ToolCallSection,
};

use super::{ExternalRedaction, FailClosed};

const VALUE: &str = "valor-do-cofre-0123456789";
const MARKER: &str = "[redacted:API_TOKEN]";

fn redactions() -> Redactions {
    let redactions = Redactions::new();
    redactions.replace_vault([("API_TOKEN".to_owned(), VALUE.to_owned())]);
    redactions
}

fn text(text: &str) -> ExternalContent {
    ExternalContent::Text {
        text: text.to_owned(),
    }
}

/// O texto de cada evento, num só, para conferir que o valor não aparece.
fn shown(events: &[ExternalEvent]) -> String {
    format!("{events:?}")
}

#[test]
fn the_pieces_of_a_compaction_summary_and_of_a_session_message_come_out_as_one_marker() {
    let (head, tail) = VALUE.split_at(9);
    let mut redaction = ExternalRedaction::new(redactions());
    let mut events = Vec::new();
    for (id, piece) in [("c-1", head), ("c-1", tail)] {
        events.extend(redaction.apply(ExternalEvent::CompactionSummary {
            compaction_id: id.to_owned(),
            content: text(piece),
        }));
    }
    for piece in [head, tail] {
        events.extend(redaction.apply(ExternalEvent::SessionMessageChunk {
            message_id: "s-1".to_owned(),
            content: text(piece),
        }));
    }
    events.extend(redaction.finish(false));

    assert!(!shown(&events).contains(head), "{events:?}");
    assert_eq!(
        events,
        [
            ExternalEvent::CompactionSummary {
                compaction_id: "c-1".to_owned(),
                content: text(MARKER),
            },
            ExternalEvent::SessionMessageChunk {
                message_id: "s-1".to_owned(),
                content: text(MARKER),
            },
        ]
    );
}

#[test]
fn a_chunk_that_is_not_text_closes_the_message_and_comes_out_redacted() {
    let mut redaction = ExternalRedaction::new(redactions());
    let chunk = |content| ExternalEvent::MessageChunk {
        kind: MessageKind::Agent,
        message_id: "m-1".to_owned(),
        content,
    };
    let link = ExternalContent::ResourceLink {
        uri: format!("file:///{VALUE}"),
        name: "arquivo".to_owned(),
        title: None,
        description: None,
        mime_type: None,
        size: None,
    };

    let mut events = redaction.apply(chunk(text("antes valor-do")));
    events.extend(redaction.apply(chunk(link)));

    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[0], chunk(text("antes ")));
    assert_eq!(events[1], chunk(text("valor-do")));
    assert!(shown(&events[2..]).contains(MARKER), "{events:?}");
    assert!(!shown(&events).contains(VALUE), "{events:?}");
}

#[test]
fn the_output_of_a_terminal_is_held_across_pieces_until_the_command_ends() {
    let (head, tail) = VALUE.split_at(9);
    let mut redaction = ExternalRedaction::new(redactions());
    let output = |data: &str| ExternalEvent::TerminalOutput {
        terminal_id: "t-1".into(),
        data: data.as_bytes().to_vec(),
    };

    let mut events = redaction.apply(output(&format!("saída {head}")));
    events.extend(redaction.apply(output(&format!("{tail} e valor-do"))));
    let mut ended = TerminalPatch::new("t-1");
    ended.exit_status = Patch::Set(TerminalExit {
        exit_code: Some(0),
        signal: None,
    });
    ended.command = Patch::Set(format!("cat {VALUE}"));
    events.extend(redaction.apply(ExternalEvent::Terminal(ended)));

    let data: Vec<u8> = events
        .iter()
        .filter_map(|event| match event {
            ExternalEvent::TerminalOutput { data, .. } => Some(data.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        String::from_utf8(data).unwrap(),
        format!("saída {MARKER} e valor-do")
    );
    assert!(
        matches!(events.last(), Some(ExternalEvent::Terminal(patch)) if patch.command == Patch::Set(format!("cat {MARKER}"))),
        "{events:?}"
    );
}

#[test]
fn a_whole_terminal_output_replaces_what_was_held_and_the_end_lets_go_of_the_rest() {
    let mut redaction = ExternalRedaction::new(redactions());
    let held = redaction.apply(ExternalEvent::TerminalOutput {
        terminal_id: "t-1".into(),
        data: b"valor-do".to_vec(),
    });
    let mut whole = TerminalPatch::new("t-1");
    whole.output = Patch::Set(format!("tudo {VALUE}").into_bytes());
    let replaced = redaction.apply(ExternalEvent::Terminal(whole));
    let open = redaction.apply(ExternalEvent::TerminalOutput {
        terminal_id: "t-2".into(),
        data: b"fim valor-do".to_vec(),
    });
    let end = redaction.finish(false);

    assert_eq!(held, []);
    assert!(
        matches!(&replaced[..], [ExternalEvent::Terminal(patch)] if patch.output == Patch::Set(format!("tudo {MARKER}").into_bytes())),
        "{replaced:?}"
    );
    assert_eq!(
        open,
        [ExternalEvent::TerminalOutput {
            terminal_id: "t-2".into(),
            data: b"fim ".to_vec(),
        }]
    );
    assert_eq!(
        end,
        [ExternalEvent::TerminalOutput {
            terminal_id: "t-2".into(),
            data: b"valor-do".to_vec(),
        }]
    );
}

#[test]
fn an_aborted_turn_turns_a_held_start_of_a_value_into_its_marker() {
    let mut redaction = ExternalRedaction::new(redactions());
    let shown = redaction.apply(ExternalEvent::MessageChunk {
        kind: MessageKind::Agent,
        message_id: "m-1".to_owned(),
        content: text("parou em valor-do"),
    });
    let end = redaction.finish(true);

    assert_eq!(
        end,
        [ExternalEvent::MessageChunk {
            kind: MessageKind::Agent,
            message_id: "m-1".to_owned(),
            content: text(MARKER),
        }]
    );
    assert!(!format!("{shown:?}").contains("valor-do"));
}

#[test]
fn an_aborted_turn_turns_a_held_start_of_a_value_in_a_terminal_into_its_marker() {
    let mut redaction = ExternalRedaction::new(redactions());
    let shown = redaction.apply(ExternalEvent::TerminalOutput {
        terminal_id: "t-1".into(),
        data: b"STRIPE_SECRET=valor-do".to_vec(),
    });
    let end = redaction.finish(true);

    assert!(!format!("{shown:?}").contains("valor-do"), "{shown:?}");
    assert_eq!(
        end,
        [ExternalEvent::TerminalOutput {
            terminal_id: "t-1".into(),
            data: MARKER.as_bytes().to_vec(),
        }]
    );
}

#[test]
fn a_value_whose_redaction_does_not_parse_back_goes_as_the_marker_and_never_as_it_came() {
    // O valor é a tag do status: o marcador nela não volta ao tipo.
    let redactions = Redactions::new();
    redactions.replace_vault([("STATUS".to_owned(), "in_progress".to_owned())]);
    let redaction = ExternalRedaction::new(redactions);
    let plan = Plan {
        plan_id: "p-1".to_owned(),
        content: PlanContent::Items {
            entries: vec![PlanEntry {
                content: "segue in_progress".to_owned(),
                priority: PlanPriority::High,
                status: PlanStatus::InProgress,
            }],
        },
    };

    let shown = redaction.whole(ExternalEvent::Plan(plan));

    assert_eq!(
        shown,
        ExternalEvent::Plan(Plan {
            plan_id: "p-1".to_owned(),
            content: PlanContent::Markdown {
                markdown: "[redacted]".to_owned(),
                path: None,
            },
        })
    );
}

#[test]
fn the_commands_and_the_config_options_have_their_texts_redacted() {
    let redaction = ExternalRedaction::new(redactions());
    let secret = format!("usa {VALUE}");
    let commands = ExternalEvent::Commands(vec![Command {
        name: "deploy".to_owned(),
        description: secret.clone(),
        input_hint: Some(secret.clone()),
    }]);
    let options = ExternalEvent::ConfigOptions(vec![ConfigOption {
        config_id: "modo".to_owned(),
        name: secret.clone(),
        description: Some(secret),
        category: None,
        value: ConfigValue::Boolean {
            current_value: true,
        },
    }]);

    let shown = format!(
        "{:?}",
        [redaction.whole(commands), redaction.whole(options)]
    );

    assert!(!shown.contains(VALUE), "{shown}");
    assert_eq!(shown.matches(MARKER).count(), 4, "{shown}");
    assert!(
        shown.contains("deploy") && shown.contains("modo"),
        "{shown}"
    );
}

#[test]
fn the_events_that_come_whole_have_each_text_redacted() {
    let redactions = redactions();
    let secret = format!("com {VALUE}");
    let mut tool_call = ToolCallPatch::new("call-1");
    tool_call.title = Patch::Set(secret.clone());
    tool_call.raw_input = Patch::Set(json!({ "command": secret }));
    tool_call.raw_output = Patch::Set(json!({ "stdout": secret }));
    tool_call.sections = Patch::Set(vec![ToolCallSection::Content(text(&secret))]);
    let mut subagent = SubagentPatch::new("sess-2");
    subagent.title = Patch::Set(secret.clone());
    subagent.description = Patch::Set(secret.clone());
    let mut session_message = SessionMessagePatch::new("s-1");
    session_message.content = Patch::Set(vec![text(&secret)]);
    let events = [
        ExternalEvent::Message {
            kind: MessageKind::Agent,
            message_id: "m-1".to_owned(),
            content: vec![text(&secret)],
        },
        ExternalEvent::ToolCall(tool_call),
        ExternalEvent::ToolCallContent {
            tool_call_id: "call-1".into(),
            section: ToolCallSection::Content(text(&secret)),
        },
        ExternalEvent::Plan(Plan {
            plan_id: "p-1".to_owned(),
            content: PlanContent::Markdown {
                markdown: secret.clone(),
                path: None,
            },
        }),
        ExternalEvent::Notice(Notice {
            severity: NoticeSeverity::Warning,
            title: secret.clone(),
            description: Some(secret.clone()),
        }),
        ExternalEvent::Compaction(CompactionPatch {
            compaction_id: "c-1".to_owned(),
            status: CompactionStatus::Failed,
            summary: Patch::Set(vec![text(&secret)]),
            error: Patch::Set(secret.clone()),
        }),
        ExternalEvent::Subagent(subagent),
        ExternalEvent::SessionMessage(session_message),
        ExternalEvent::Title(Some(secret.clone())),
        ExternalEvent::PlanRemoved {
            plan_id: "p-1".to_owned(),
        },
    ];

    for event in events {
        let redacted = ExternalRedaction::new(redactions.clone()).apply(event.clone());
        let shown = format!("{redacted:?}");
        assert!(!shown.contains(VALUE), "{shown}");
        if !matches!(event, ExternalEvent::PlanRemoved { .. }) {
            assert!(shown.contains(MARKER), "{shown}");
        }
        assert_eq!(redacted.len(), 1, "{shown}");
    }
}

#[test]
fn each_value_that_fails_closed_keeps_its_ids_and_loses_its_text() {
    let marker = || text("[redacted]");
    assert_eq!(text(VALUE).redacted(), marker());
    assert_eq!(
        vec![ToolCallSection::Content(text(VALUE))].redacted(),
        [ToolCallSection::Content(marker())]
    );
    let notice = Notice {
        severity: NoticeSeverity::Warning,
        title: VALUE.to_owned(),
        description: Some(VALUE.to_owned()),
    }
    .redacted();
    assert_eq!(
        notice,
        Notice {
            severity: NoticeSeverity::Warning,
            title: "[redacted]".to_owned(),
            description: None,
        }
    );
    assert_eq!(json!({ "stdout": VALUE }).redacted(), json!("[redacted]"));
}
