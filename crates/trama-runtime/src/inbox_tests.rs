use super::*;

fn failed(category: FailureCategory, resume_at: Option<Timestamp>) -> TurnState {
    TurnState::Failed {
        category,
        message: "out of credit".to_owned(),
        resume_at,
    }
}

#[test]
fn a_turn_that_failed_on_the_quota_tells_the_usage_limit() {
    let turn = TurnId::new();
    let at = Timestamp::from_millis(5_000);

    for category in [
        FailureCategory::BillingOrQuota,
        FailureCategory::RateLimited,
    ] {
        assert_eq!(
            ended(turn, failed(category, None)),
            Some(NotificationSubject::UsageLimit {
                turn,
                resume_at: None,
                will_resume: false,
            })
        );
    }
    assert_eq!(
        ended(turn, failed(FailureCategory::RateLimited, Some(at))),
        Some(NotificationSubject::UsageLimit {
            turn,
            resume_at: Some(at),
            will_resume: false,
        })
    );
    assert_eq!(
        ended(turn, failed(FailureCategory::Overloaded, None)),
        Some(NotificationSubject::TurnFailed {
            turn,
            message: "out of credit".to_owned()
        })
    );
    assert_eq!(ended(turn, TurnState::Cancelled), None);
}
