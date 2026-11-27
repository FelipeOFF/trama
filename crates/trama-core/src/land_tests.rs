use super::*;

fn report(outcome: LandOutcome, target: &str, commit: &str, ci: &str) -> LandReport {
    LandReport {
        outcome,
        target: Some(target.to_owned()),
        commit: Some(commit.to_owned()),
        ci_status: Some(ci.to_owned()),
        reason: None,
    }
}

#[test]
fn the_block_at_the_end_of_the_reply_gives_the_result() {
    let text = "Pushed and CI is green.\n\n<land-result outcome=\"landed\" target=\"main\" \
                commit=\"abc1234\" ci-status=\"passed\" />";

    assert_eq!(
        LandReport::find(text),
        Some(report(LandOutcome::Landed, "main", "abc1234", "passed"))
    );
}

#[test]
fn the_last_block_wins_and_quotes_are_optional() {
    let text = "<land-result outcome=\"landed\" target=main>\nthen it broke\n\
                <land-result outcome=failed target='release/1.0' commit=ff00 ci-status=failed>\
                CI failed</land-result>";

    assert_eq!(
        LandReport::find(text),
        Some(LandReport {
            reason: Some("CI failed".to_owned()),
            ..report(LandOutcome::Failed, "release/1.0", "ff00", "failed")
        })
    );
}

#[test]
fn missing_attributes_on_failure_stay_empty_and_explanations_are_kept() {
    assert_eq!(
        LandReport::find("The pull request was closed.\n\n<land-result outcome=\"failed\" />"),
        Some(LandReport {
            outcome: LandOutcome::Failed,
            target: None,
            commit: None,
            ci_status: None,
            reason: Some("The pull request was closed.".to_owned()),
        })
    );
}

#[test]
fn a_success_needs_a_target_commit_and_finished_ci() {
    for text in [
        "<land-result outcome=\"landed\" />",
        "<land-result outcome=\"landed\" target=main commit=abc1234 />",
        "<land-result outcome=\"landed\" target=main commit=unknown ci-status=passed />",
        "<land-result outcome=\"landed\" target=main commit=abc1234 ci-status=pending />",
    ] {
        assert_eq!(LandReport::find(text), None, "{text}");
    }
    assert_eq!(LandReport::find("<land-result outcome=\"maybe\" />"), None);
    assert_eq!(LandReport::find("no block here"), None);
    assert_eq!(LandReport::find("<land-result outcome=\"landed\""), None);
}

#[test]
fn examples_and_opening_tags_are_not_results() {
    for text in [
        "```xml\n<land-result outcome=\"landed\" />\n```",
        "Example: <land-result outcome=\"landed\" />",
        "<land-result outcome=\"landed\" />\nThe merge stopped.",
        "<land-result outcome=\"landed\">",
    ] {
        assert_eq!(LandReport::find(text), None, "{text}");
    }
}

#[test]
fn the_block_reads_back_as_the_agent_wrote_it() {
    let block = report(LandOutcome::Landed, "main", "abc1234", "passed").block();

    assert_eq!(
        block,
        "<land-result outcome=\"landed\" target=\"main\" commit=\"abc1234\" ci-status=\"passed\" />"
    );
    assert_eq!(
        LandReport::find(&block),
        Some(report(LandOutcome::Landed, "main", "abc1234", "passed"))
    );
}
