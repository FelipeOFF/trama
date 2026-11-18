// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

fn all() -> [TurnState; 6] {
    [
        TurnState::Pending,
        TurnState::Streaming,
        TurnState::Waiting {
            resume_at: Timestamp::from_millis(5),
        },
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        TurnState::Cancelled,
        TurnState::Failed {
            category: FailureCategory::Network,
            message: "falhou".to_owned(),
            resume_at: None,
        },
    ]
}

#[test]
fn the_transitions_are_exactly_the_decided_ones() {
    let allowed = [
        ("pending", "streaming"),
        ("pending", "waiting"),
        ("pending", "cancelled"),
        ("pending", "failed"),
        ("streaming", "waiting"),
        ("streaming", "completed"),
        ("streaming", "cancelled"),
        ("streaming", "failed"),
        ("waiting", "streaming"),
        ("waiting", "cancelled"),
        ("waiting", "failed"),
    ];
    for from in all() {
        for to in all() {
            let expected = allowed.contains(&(from.as_str(), to.as_str()));
            assert_eq!(
                from.check_transition(&to).is_ok(),
                expected,
                "{} -> {}",
                from.as_str(),
                to.as_str()
            );
        }
    }
}

#[test]
fn a_final_state_never_changes() {
    for from in all().into_iter().filter(TurnState::is_final) {
        for to in all() {
            assert_eq!(
                from.check_transition(&to),
                Err(InvalidTransition {
                    from: from.as_str(),
                    to: to.as_str()
                })
            );
        }
    }
}

#[test]
fn a_usage_limit_with_a_return_time_waits_until_it_when_auto_resume_is_on() {
    let resume_at = Timestamp::from_millis(9_000);
    assert_eq!(
        TurnState::after_usage_limit(Some(resume_at), true, "limite".to_owned()),
        TurnState::Waiting { resume_at }
    );
}

#[test]
fn a_usage_limit_without_a_return_time_fails_as_rate_limited() {
    for auto_resume in [true, false] {
        assert_eq!(
            TurnState::after_usage_limit(None, auto_resume, "limite".to_owned()),
            TurnState::Failed {
                category: FailureCategory::RateLimited,
                message: "limite".to_owned(),
                resume_at: None,
            }
        );
    }
}

#[test]
fn with_auto_resume_off_a_usage_limit_fails_and_keeps_the_return_time() {
    let resume_at = Timestamp::from_millis(9_000);
    assert_eq!(
        TurnState::after_usage_limit(Some(resume_at), false, "limite".to_owned()),
        TurnState::Failed {
            category: FailureCategory::RateLimited,
            message: "limite".to_owned(),
            resume_at: Some(resume_at),
        }
    );
}

#[test]
fn waiting_resumes_to_streaming_and_can_be_cancelled_or_fail() {
    let waiting = TurnState::Waiting {
        resume_at: Timestamp::from_millis(1),
    };
    assert!(waiting.check_transition(&TurnState::Streaming).is_ok());
    assert!(waiting.check_transition(&TurnState::Cancelled).is_ok());
    assert!(waiting.is_open());
}

#[test]
fn stop_reasons_and_failure_categories_read_back_from_their_stored_names() {
    let stops: Vec<_> = StopReason::ALL
        .into_iter()
        .map(StopReason::as_str)
        .collect();
    assert_eq!(
        stops,
        [
            "end_turn",
            "max_tokens",
            "tool_use",
            "stop_sequence",
            "refusal"
        ]
    );
    let categories: Vec<_> = FailureCategory::ALL
        .into_iter()
        .map(FailureCategory::as_str)
        .collect();
    assert_eq!(
        categories,
        [
            "prompt_too_long",
            "invalid_encrypted_content",
            "authentication",
            "permission_denied",
            "content_policy",
            "not_found",
            "billing_or_quota",
            "rate_limited",
            "overloaded",
            "invalid_request",
            "conflict",
            "timeout",
            "server_error",
            "unknown",
            "network",
            "internal"
        ]
    );
    for stop in StopReason::ALL {
        assert_eq!(stop.as_str().parse::<StopReason>(), Ok(stop));
    }
    for category in FailureCategory::ALL {
        assert_eq!(category.as_str().parse::<FailureCategory>(), Ok(category));
    }
    assert!("timeout".parse::<StopReason>().is_err());
    assert_eq!(
        "cosmic_ray".parse::<FailureCategory>(),
        Err(UnknownName {
            kind: "FailureCategory",
            value: "cosmic_ray".to_owned()
        })
    );
}

#[test]
fn a_prompt_too_long_carries_the_prompt_tokens_when_known_but_its_name_does_not() {
    let known = FailureCategory::PromptTooLong {
        tokens: Some(250_000),
    };
    let unknown = FailureCategory::PromptTooLong { tokens: None };

    assert_ne!(known, unknown);
    assert_eq!(known.as_str(), "prompt_too_long");
    assert_eq!("prompt_too_long".parse::<FailureCategory>(), Ok(unknown));
}

#[test]
fn pending_streaming_and_waiting_are_the_open_states() {
    let open: Vec<_> = all()
        .iter()
        .filter(|state| state.is_open())
        .map(TurnState::as_str)
        .collect();
    assert_eq!(open, ["pending", "streaming", "waiting"]);
}

#[test]
fn failure_category_names_are_available_in_constant_context() {
    const NAMES: [&str; 4] = [
        FailureCategory::PromptTooLong { tokens: Some(12) }.as_str(),
        FailureCategory::Network.as_str(),
        FailureCategory::Internal.as_str(),
        FailureCategory::Unknown.as_str(),
    ];
    assert_eq!(NAMES, ["prompt_too_long", "network", "internal", "unknown"]);
}
