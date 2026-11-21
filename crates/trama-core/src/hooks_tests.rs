// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::HashSet;

use super::*;
use crate::Timestamp;

/// A lista de eventos do Claude Code 2.1.325, na ordem em que ele a declara.
const CLAUDE_CODE_EVENTS: [&str; 33] = [
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PostToolBatch",
    "Notification",
    "UserPromptSubmit",
    "UserPromptExpansion",
    "SessionStart",
    "SessionEnd",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "PreCompact",
    "PostCompact",
    "PreModelSwitch",
    "PostModelSwitch",
    "PermissionRequest",
    "PermissionDenied",
    "Setup",
    "TeammateIdle",
    "TaskCreated",
    "TaskCompleted",
    "Elicitation",
    "ElicitationResult",
    "ConfigChange",
    "WorktreeCreate",
    "WorktreeRemove",
    "InstructionsLoaded",
    "CwdChanged",
    "FileChanged",
    "DirectoryAdded",
    "MessageDisplay",
];

#[test]
fn the_names_are_the_claude_code_events_in_order() {
    let names: Vec<&str> = HookEvent::ALL.iter().map(|event| event.as_str()).collect();
    assert_eq!(names, CLAUDE_CODE_EVENTS);
}

#[test]
fn every_event_round_trips_through_its_name() {
    for event in HookEvent::ALL {
        assert_eq!(event.as_str().parse::<HookEvent>(), Ok(event));
        assert_eq!(event.to_string(), event.as_str());
    }
}

#[test]
fn the_thirty_three_events_are_distinct() {
    let names: HashSet<&str> = HookEvent::ALL.iter().map(|event| event.as_str()).collect();
    assert_eq!(names.len(), 33);
}

#[test]
fn each_failure_category_becomes_the_stop_failure_error_of_the_spec_table() {
    use FailureCategory::*;
    // A tabela da spec do M3a (F09).
    let table = [
        (RateLimited, "rate_limit"),
        (Authentication, "authentication_failed"),
        (PermissionDenied, "authentication_failed"),
        (BillingOrQuota, "billing_error"),
        (NotFound, "model_not_found"),
        (Overloaded, "server_error"),
        (Timeout, "server_error"),
        (ServerError, "server_error"),
        (PromptTooLong { tokens: None }, "invalid_request"),
        (InvalidRequest, "invalid_request"),
        (InvalidEncryptedContent, "invalid_request"),
        (ContentPolicy, "invalid_request"),
        (Conflict, "invalid_request"),
        (Unknown, "unknown"),
        (Network, "unknown"),
        (Internal, "unknown"),
    ];
    let covered: HashSet<_> = table.iter().map(|(category, _)| *category).collect();
    assert_eq!(covered, HashSet::from(FailureCategory::ALL));

    for (category, error) in table {
        assert_eq!(
            StopFailureError::for_failure(category).as_str(),
            error,
            "{}",
            category.as_str()
        );
    }
    assert_eq!(
        StopFailureError::for_failure(PromptTooLong {
            tokens: Some(250_000)
        }),
        StopFailureError::InvalidRequest
    );
}

fn failed(category: FailureCategory) -> TurnState {
    TurnState::Failed {
        category,
        message: "falhou".to_owned(),
        resume_at: None,
    }
}

#[test]
fn a_turn_that_hit_the_output_limit_stays_completed_but_fires_stop_failure() {
    let state = TurnState::Completed {
        stop: StopReason::MaxTokens,
    };
    assert_eq!(
        TurnEndHook::for_state(&state),
        Some(TurnEndHook::StopFailure(StopFailureError::MaxOutputTokens))
    );
    assert_eq!(
        StopFailureError::MaxOutputTokens.to_string(),
        "max_output_tokens"
    );
}

#[test]
fn the_other_completed_turns_fire_stop() {
    for stop in [
        StopReason::EndTurn,
        StopReason::ToolUse,
        StopReason::StopSequence,
        StopReason::Refusal,
    ] {
        assert_eq!(
            TurnEndHook::for_state(&TurnState::Completed { stop }),
            Some(TurnEndHook::Stop),
            "{}",
            stop.as_str()
        );
    }
}

#[test]
fn a_failed_turn_fires_stop_failure_with_the_error_of_its_category() {
    assert_eq!(
        TurnEndHook::for_state(&failed(FailureCategory::BillingOrQuota)),
        Some(TurnEndHook::StopFailure(StopFailureError::BillingError))
    );
    assert_eq!(
        TurnEndHook::for_state(&failed(FailureCategory::Network)),
        Some(TurnEndHook::StopFailure(StopFailureError::Unknown))
    );
    let limited = TurnState::Failed {
        category: FailureCategory::RateLimited,
        message: "limite".to_owned(),
        resume_at: Some(Timestamp::from_millis(9_000)),
    };
    assert_eq!(
        TurnEndHook::for_state(&limited),
        Some(TurnEndHook::StopFailure(StopFailureError::RateLimit))
    );
}

#[test]
fn a_cancelled_or_open_turn_fires_no_stop_hook() {
    for state in [
        TurnState::Cancelled,
        TurnState::Pending,
        TurnState::Streaming,
        TurnState::Waiting {
            resume_at: Timestamp::from_millis(9_000),
        },
    ] {
        assert_eq!(TurnEndHook::for_state(&state), None, "{}", state.as_str());
    }
}

#[test]
fn each_turn_end_hook_is_its_claude_code_event() {
    assert_eq!(TurnEndHook::Stop.event(), HookEvent::Stop);
    assert_eq!(
        TurnEndHook::StopFailure(StopFailureError::Unknown).event(),
        HookEvent::StopFailure
    );
}

#[test]
fn an_unknown_name_is_refused_with_a_typed_error() {
    assert_eq!(
        "pretooluse".parse::<HookEvent>(),
        Err(UnknownHookEvent("pretooluse".to_owned()))
    );
    assert!("".parse::<HookEvent>().is_err());
}

#[test]
fn the_matcher_of_each_event_sees_the_field_of_the_claude_code() {
    let fields: Vec<(&str, Option<&str>)> = [
        HookEvent::PreToolUse,
        HookEvent::PermissionDenied,
        HookEvent::SessionStart,
        HookEvent::DirectoryAdded,
        HookEvent::Setup,
        HookEvent::PreCompact,
        HookEvent::InstructionsLoaded,
        HookEvent::UserPromptExpansion,
        HookEvent::Notification,
        HookEvent::SubagentStop,
        HookEvent::StopFailure,
        HookEvent::FileChanged,
        HookEvent::PostModelSwitch,
        HookEvent::ElicitationResult,
        HookEvent::SessionEnd,
        HookEvent::UserPromptSubmit,
        HookEvent::Stop,
        HookEvent::WorktreeRemove,
    ]
    .into_iter()
    .map(|event| (event.as_str(), event.matcher_field()))
    .collect();

    assert_eq!(
        fields,
        [
            ("PreToolUse", Some("tool_name")),
            ("PermissionDenied", Some("tool_name")),
            ("SessionStart", Some("source")),
            ("DirectoryAdded", Some("source")),
            ("Setup", Some("trigger")),
            ("PreCompact", Some("trigger")),
            ("InstructionsLoaded", Some("load_reason")),
            ("UserPromptExpansion", Some("command_name")),
            ("Notification", Some("notification_type")),
            ("SubagentStop", Some("agent_type")),
            ("StopFailure", Some("error")),
            ("FileChanged", Some("file_path")),
            ("PostModelSwitch", Some("to_model")),
            ("ElicitationResult", Some("mcp_server_name")),
            ("SessionEnd", Some("reason")),
            ("UserPromptSubmit", None),
            ("Stop", None),
            ("WorktreeRemove", None),
        ]
    );
    let without: Vec<&str> = HookEvent::ALL
        .into_iter()
        .filter(|event| event.matcher_field().is_none())
        .map(HookEvent::as_str)
        .collect();
    assert_eq!(
        without,
        [
            "PostToolBatch",
            "UserPromptSubmit",
            "Stop",
            "TeammateIdle",
            "TaskCreated",
            "TaskCompleted",
            "WorktreeCreate",
            "WorktreeRemove",
            "CwdChanged",
            "MessageDisplay",
        ]
    );
}
