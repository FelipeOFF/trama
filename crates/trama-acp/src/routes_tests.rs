use super::{ConfigSetting, Routes, schema};
use trama_core::external::{ConfigOption, ConfigValue};

#[test]
fn the_title_subscription_outlives_the_background_listener() {
    use super::{Patch, acp, mpsc, watch};
    let routes = Routes::default();
    let session = schema::SessionId::new("session");
    let (sender, _events) = mpsc::unbounded_channel();
    let (title, titles) = watch::channel(Patch::Unchanged);
    let background = routes
        .register_background(session.clone(), sender, title)
        .unwrap();

    routes.remove_background(&session, background);
    assert!(titles.has_changed().is_ok());
    let (turn, _events) = mpsc::unbounded_channel();
    routes.open(session.clone(), turn).unwrap();
    routes.handle_notification(acp::UntypedMessage::new("session/update", serde_json::json!({
        "sessionId": "session", "update": {"sessionUpdate": "session_info_update", "title": "Durante"}
    })).unwrap());

    assert_eq!(*titles.borrow(), Patch::Set("Durante".to_owned()));
    routes.remove_session(&session, background);
    assert!(titles.has_changed().is_err());
}

fn options(enabled: bool) -> Vec<ConfigOption> {
    vec![ConfigOption {
        config_id: "enabled".to_owned(),
        name: "Enabled".to_owned(),
        description: None,
        category: None,
        value: ConfigValue::Boolean {
            current_value: enabled,
        },
    }]
}

#[test]
fn an_older_response_cannot_replace_a_completed_newer_config() {
    let routes = Routes::default();
    let session = schema::SessionId::new("session");
    routes.initial_config(&session, options(false));
    let older = routes
        .begin_config(&session, "enabled", &ConfigSetting::Boolean(false))
        .unwrap();
    let newer = routes
        .begin_config(&session, "enabled", &ConfigSetting::Boolean(true))
        .unwrap();

    routes.complete_config(&session, newer, options(true));
    assert_eq!(routes.config_options(&session), options(true));
    routes.complete_config(&session, older, options(false));
    assert_eq!(routes.config_options(&session), options(true));
}

#[test]
fn a_completed_config_request_cannot_publish_a_second_result() {
    let routes = Routes::default();
    let session = schema::SessionId::new("session");
    routes.initial_config(&session, options(false));
    let revision = routes
        .begin_config(&session, "enabled", &ConfigSetting::Boolean(true))
        .unwrap();

    routes.complete_config(&session, revision, options(true));
    assert_eq!(routes.config_options(&session), options(true));
    routes.complete_config(&session, revision, options(false));
    assert_eq!(routes.config_options(&session), options(true));
}
