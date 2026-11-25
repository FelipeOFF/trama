use super::*;

#[test]
fn the_socket_redacts_prompt_text_without_changing_how_the_client_answers() {
    let redactions = Redactions::new();
    redactions.replace_vault([("API_TOKEN".to_owned(), "synthetic-secret".to_owned())]);
    let mode = trama_acp::ElicitationMode::Form {
        schema: serde_json::json!({ "type": "object" }),
    };
    let mut event = WireEvent::McpElicitation {
        key: 7,
        server: "example".to_owned(),
        message: "Confirm synthetic-secret?".to_owned(),
        mode: mode.clone(),
    };

    redact_event(&mut event, &redactions);

    assert_eq!(
        event,
        WireEvent::McpElicitation {
            key: 7,
            server: "example".to_owned(),
            message: "Confirm [redacted:API_TOKEN]?".to_owned(),
            mode,
        }
    );
}
