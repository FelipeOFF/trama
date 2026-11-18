use super::{ConfigSetting, Routes, schema};
use trama_core::external::{ConfigOption, ConfigValue};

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
