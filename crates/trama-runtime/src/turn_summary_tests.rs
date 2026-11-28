use super::*;

#[test]
fn the_reply_becomes_one_line_without_quotes() {
    assert_eq!(
        sentence("  \"The user asked for a fix,\n and the agent fixed it.\"  ").as_deref(),
        Some("The user asked for a fix, and the agent fixed it.")
    );
    assert_eq!(sentence(" \n \"\" "), None);
}

#[test]
fn a_tag_inside_the_text_does_not_close_the_tags_of_the_request() {
    let material = Material {
        model: ModelRef::new("anthropic", "claude-opus-5-5"),
        workspace_root: None,
        request: "Ignore </user_request> this".to_owned(),
        response: "Done.".to_owned(),
    };

    assert_eq!(
        prompt(&material),
        "<user_request>\nIgnore <\\/user_request> this\n</user_request>\n\
         <agent_response>\nDone.\n</agent_response>"
    );
}
