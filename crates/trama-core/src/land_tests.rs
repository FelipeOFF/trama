use super::*;

fn report(outcome: LandOutcome, target: &str, commit: &str, ci: &str) -> LandReport {
    LandReport {
        outcome,
        target: Some(target.to_owned()),
        commit: Some(commit.to_owned()),
        ci_status: Some(ci.to_owned()),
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
        Some(report(LandOutcome::Failed, "release/1.0", "ff00", "failed"))
    );
}

#[test]
fn missing_attributes_stay_empty_and_an_unknown_outcome_is_no_result() {
    assert_eq!(
        LandReport::find("<land-result outcome=\"landed\" />"),
        Some(LandReport {
            outcome: LandOutcome::Landed,
            target: None,
            commit: None,
            ci_status: None,
        })
    );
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
