//! The page Settings › LLM Providers (#228) in the GPUI test context: ⌘, opens it in the
//! Settings window, a key put, changed or removed there changes the open thread's model selector
//! at once, and nothing of the key reaches the settings file.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use gpui::{Entity, Modifiers, VisualTestContext, WindowHandle};
use serde_json::json;
use trama_app::llm_providers::LlmProvidersPage;
use trama_app::settings_window::{self, SettingsWindow};
use trama_app::{ThreadView, TramaWindow};

use crate::common::{Env, Reply, answer, open_thread, shows, until};

/// Where the fake `OpenRouter` lists its models, on the test's server.
const OPENROUTER: &str = "/openrouter";

fn click(cx: &mut VisualTestContext, selector: &str) {
    let selector = Box::leak(selector.to_owned().into_boxed_str());
    let mut target = None;
    until(cx, |cx| {
        target = cx.debug_bounds(selector);
        target.is_some()
    });
    cx.simulate_click(target.unwrap().center(), Modifiers::none());
}

/// The `OpenRouter` of the settings on the test's server, with one model.
fn openrouter(env: &Env) {
    env.server.always(
        "GET",
        &format!("{OPENROUTER}/models"),
        Reply::json(
            200,
            json!({ "data": [{ "id": "moonshotai/kimi-k3", "name": "Kimi K3" }] }),
        ),
    );
    fs::write(
        env.settings_file(),
        json!({ "providers": { "openrouter": {
            "base_url": format!("{}{OPENROUTER}", env.server.base_url())
        } } })
        .to_string(),
    )
    .unwrap();
}

/// Opens the Settings window with ⌘, from the main window, and gives its context.
fn open_settings(cx: &mut VisualTestContext) -> (WindowHandle<SettingsWindow>, VisualTestContext) {
    let keys = if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    };
    cx.simulate_keystrokes(keys);
    let mut handle = None;
    until(cx, |cx| {
        handle = cx.update(|_, cx| settings_window::current(cx));
        handle.is_some()
    });
    let handle = handle.unwrap();
    let mut settings = VisualTestContext::from_window(handle.into(), cx);
    // Tall enough for every section without scrolling.
    settings.simulate_resize(gpui::size(gpui::px(920.), gpui::px(2400.)));
    until(&mut settings, |cx| {
        page(handle, cx).read_with(cx, |page, _| page.keys_loaded())
    });
    (handle, settings)
}

fn page(handle: WindowHandle<SettingsWindow>, cx: &VisualTestContext) -> Entity<LlmProvidersPage> {
    handle
        .read_with(cx, |window, _| window.page().clone())
        .unwrap()
}

/// The sources of the open thread's model selector, as its catalog has them now.
fn sources(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Vec<String> {
    view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .catalog()
            .map(|catalog| {
                catalog
                    .sources
                    .iter()
                    .map(|source| source.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn opened<'a>(
    env: &Env,
    cx: &'a mut gpui::TestAppContext,
) -> (
    Entity<TramaWindow>,
    Entity<ThreadView>,
    &'a mut VisualTestContext,
) {
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    view.update(cx, |view, cx| {
        view.store().update(cx, |store, cx| store.load_catalog(cx));
    });
    until(cx, |cx| {
        sources(&view, cx).contains(&"anthropic".to_owned())
    });
    (window, view, cx)
}

#[gpui::test]
fn the_comma_shortcut_opens_the_llm_providers_page_with_each_provider(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    let (_window, cx) = env.open(cx);

    let (_, mut settings) = open_settings(cx);

    assert!(shows(
        &mut settings,
        "settings-nav-llm-providers".to_owned()
    ));
    assert!(shows(
        &mut settings,
        "settings-page-llm-providers".to_owned()
    ));
    for id in [
        "anthropic",
        "openai",
        "google",
        "openrouter",
        "opencode",
        "opencode-go",
        "xai",
    ] {
        assert!(shows(&mut settings, format!("provider-key-{id}")), "{id}");
    }
    // The test's key of Anthropic comes from the environment.
    assert!(shows(
        &mut settings,
        "provider-key-status-anthropic".to_owned()
    ));
    assert!(!shows(
        &mut settings,
        "provider-key-field-anthropic".to_owned()
    ));
    assert!(shows(
        &mut settings,
        "provider-key-field-openrouter".to_owned()
    ));
    assert!(shows(
        &mut settings,
        "provider-key-paste-env-opencode".to_owned()
    ));
}

#[gpui::test]
fn a_key_put_changed_and_reset_changes_the_selector_at_once(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    openrouter(&env);
    let (_window, view, cx) = opened(&env, cx);
    assert!(!sources(&view, cx).contains(&"openrouter".to_owned()));
    let (_, mut settings) = open_settings(cx);

    click(&mut settings, "provider-key-field-openrouter");
    settings.simulate_input("sk-or-first");
    settings.simulate_keystrokes("enter");

    until(&mut settings, |cx| {
        shows(cx, "provider-key-reset-openrouter".to_owned())
    });
    until(cx, |cx| {
        sources(&view, cx).contains(&"openrouter".to_owned())
    });
    let key_of = |env: &Env| {
        env.server
            .fixed_requests()
            .iter()
            .filter(|request| request.path.starts_with(OPENROUTER))
            .filter_map(|request| request.header("authorization").map(str::to_owned))
            .next_back()
    };
    assert_eq!(key_of(&env).as_deref(), Some("Bearer sk-or-first"));

    click(&mut settings, "provider-key-reset-openrouter");
    until(&mut settings, |cx| {
        shows(cx, "provider-key-field-openrouter".to_owned())
    });
    until(cx, |cx| {
        !sources(&view, cx).contains(&"openrouter".to_owned())
    });

    click(&mut settings, "provider-key-field-openrouter");
    settings.simulate_input("sk-or-second");
    click(&mut settings, "provider-key-save-openrouter");
    until(cx, |cx| {
        sources(&view, cx).contains(&"openrouter".to_owned())
    });
    assert_eq!(key_of(&env).as_deref(), Some("Bearer sk-or-second"));

    let file = fs::read_to_string(env.settings_file()).unwrap();
    assert!(!file.contains("sk-or"), "{file}");
}

#[gpui::test]
fn an_empty_key_asks_for_one(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, cx) = env.open(cx);
    let (_, mut settings) = open_settings(cx);

    click(&mut settings, "provider-key-save-openrouter");

    until(&mut settings, |cx| {
        shows(cx, "provider-key-error-openrouter".to_owned())
    });
    assert!(shows(
        &mut settings,
        "provider-key-field-openrouter".to_owned()
    ));
}

#[gpui::test]
fn the_key_of_the_opencode_login_is_imported(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let auth = env.dir.path().join("home/.local/share/opencode/auth.json");
    fs::create_dir_all(auth.parent().unwrap()).unwrap();
    fs::write(
        &auth,
        json!({ "opencode-go": { "type": "api", "key": "sk-go-opencode" } }).to_string(),
    )
    .unwrap();
    let (_window, cx) = env.open(cx);
    let (_, mut settings) = open_settings(cx);
    assert!(!shows(
        &mut settings,
        "provider-key-import-opencode".to_owned()
    ));

    click(&mut settings, "provider-key-import-opencode-go");

    until(&mut settings, |cx| {
        shows(cx, "provider-key-reset-opencode-go".to_owned())
    });
    assert!(!shows(
        &mut settings,
        "provider-key-import-opencode-go".to_owned()
    ));

    // OpenCode Zen has no variable: its paste looks for the OpenCode login, which has none.
    click(&mut settings, "provider-key-paste-env-opencode");
    until(&mut settings, |cx| {
        shows(cx, "provider-key-error-opencode".to_owned())
    });
    // A provider whose variable has no value says so.
    click(&mut settings, "provider-key-paste-env-openai");
    until(&mut settings, |cx| {
        shows(cx, "provider-key-error-openai".to_owned())
    });
}

#[gpui::test]
fn the_key_of_the_environment_variable_is_pasted(cx: &mut gpui::TestAppContext) {
    let env = Env::with(|options| {
        options.with_env(|name| match name {
            "OPENROUTER_API_KEY" => Some("sk-or-from-env".to_owned()),
            "TRAMA_CLAUDE_ACP_EXECUTABLE" => Some("/nonexistent/agent".to_owned()),
            _ => None,
        })
    });
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    assert!(!shows(
        &mut settings,
        "provider-key-reset-openrouter".to_owned()
    ));

    click(&mut settings, "provider-key-paste-env-openrouter");

    until(&mut settings, |cx| {
        shows(cx, "provider-key-reset-openrouter".to_owned())
    });
    let page = page(handle, &settings);
    let found = page.read_with(&settings, |page, _| {
        page.key_rows()
            .iter()
            .find(|row| row.provider.id == "openrouter")
            .and_then(|row| row.key.clone())
            .map(|key| key.found)
    });
    // The variable still comes first; the key is now kept too.
    assert_eq!(
        found,
        Some(Ok(Some(trama_runtime::auth::Found::Environment(
            "OPENROUTER_API_KEY"
        ))))
    );
    assert!(
        !fs::read_to_string(env.settings_file())
            .unwrap_or_default()
            .contains("sk-or")
    );
}

/// The two Anthropic models of the test's catalog.
fn two_models(env: &Env) {
    env.server.always(
        "GET",
        "/v1/models",
        crate::common::anthropic::listing(vec![
            crate::common::anthropic::listed("claude-opus-5-5", 32_000),
            crate::common::anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
}

fn models_of(view: &Entity<ThreadView>, cx: &VisualTestContext, source: &str) -> Vec<String> {
    view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .catalog()
            .and_then(|catalog| catalog.sources.iter().find(|listed| listed.id == source))
            .map(|listed| {
                listed
                    .models
                    .iter()
                    .map(|model| model.spec.model.clone())
                    .collect()
            })
            .unwrap_or_default()
    })
}

#[gpui::test]
fn an_additional_model_joins_the_selector_and_leaves_it(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    two_models(&env);
    let (_window, view, cx) = opened(&env, cx);
    let (_, mut settings) = open_settings(cx);

    click(&mut settings, "additional-model-add-anthropic");
    until(&mut settings, |cx| {
        shows(cx, "additional-model-error-anthropic".to_owned())
    });

    click(&mut settings, "additional-model-field-anthropic");
    settings.simulate_input("claude-opus-5-5-preview");
    settings.simulate_keystrokes("enter");

    until(cx, |cx| {
        models_of(&view, cx, "anthropic").contains(&"claude-opus-5-5-preview".to_owned())
    });
    assert!(!shows(
        &mut settings,
        "additional-model-error-anthropic".to_owned()
    ));
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(
        file["model_picker"]["custom_models"],
        json!([{ "provider_id": "anthropic", "model_id": "claude-opus-5-5-preview" }])
    );

    click(
        &mut settings,
        "additional-model-remove-anthropic-claude-opus-5-5-preview",
    );
    until(cx, |cx| {
        !models_of(&view, cx, "anthropic").contains(&"claude-opus-5-5-preview".to_owned())
    });
}

#[gpui::test]
fn models_shown_in_picker_hides_a_model_and_shows_all_again(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    two_models(&env);
    let (_window, view, cx) = opened(&env, cx);
    until(cx, |cx| models_of(&view, cx, "anthropic").len() == 2);
    let (handle, mut settings) = open_settings(cx);
    until(&mut settings, |cx| {
        page(handle, cx).read_with(cx, |page, _| page.catalog_loaded())
    });
    let status = |cx: &mut VisualTestContext| {
        page(handle, cx).read_with(cx, |page, _| page.shown_status("anthropic"))
    };
    assert_eq!(status(&mut settings), Some("All Shown"));
    assert!(!shows(
        &mut settings,
        "model-shown-anthropic-claude-haiku-4-5".to_owned()
    ));

    click(&mut settings, "model-preferences-anthropic");
    click(&mut settings, "model-shown-anthropic-claude-haiku-4-5");

    until(cx, |cx| {
        models_of(&view, cx, "anthropic") == ["claude-opus-5-5"]
    });
    until(&mut settings, |cx| status(cx) == Some("Some Hidden"));
    assert!(
        shows(
            &mut settings,
            "model-shown-anthropic-claude-haiku-4-5".to_owned()
        ),
        "the page still lists the hidden model"
    );

    // With a model hidden, "All Models" is off: on, it shows them all; off again, it hides
    // them all.
    click(&mut settings, "model-preferences-all-anthropic");
    until(&mut settings, |cx| status(cx) == Some("All Shown"));
    until(cx, |cx| models_of(&view, cx, "anthropic").len() == 2);
    click(&mut settings, "model-preferences-all-anthropic");
    until(&mut settings, |cx| status(cx) == Some("All Hidden"));
    until(cx, |cx| models_of(&view, cx, "anthropic").is_empty());
}
