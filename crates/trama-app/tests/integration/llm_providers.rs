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

/// Clicks the element, after scrolling the page until it is in the window.
fn click(cx: &mut VisualTestContext, selector: &str) {
    let selector = Box::leak(selector.to_owned().into_boxed_str());
    let mut target = None;
    until(cx, |cx| {
        target = cx.debug_bounds(selector);
        target.is_some()
    });
    let height = cx.update(|window, _| window.viewport_size().height);
    let mut bounds = target.unwrap();
    while bounds.bottom() > height || bounds.top() < gpui::px(0.) {
        let delta = height / 2. - bounds.center().y;
        cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(gpui::px(600.), height / 2.),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), delta)),
            ..Default::default()
        });
        cx.run_until_parked();
        let moved = cx.debug_bounds(selector).unwrap();
        if moved == bounds {
            break;
        }
        bounds = moved;
    }
    cx.simulate_click(bounds.center(), Modifiers::none());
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
        // The keys and the providers' models change the layout when they arrive.
        page(handle, cx).read_with(cx, |page, _| page.keys_loaded() && page.catalog_loaded())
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
    let key_of = |env: &Env| {
        env.server
            .fixed_requests()
            .iter()
            .filter(|request| request.path.starts_with(OPENROUTER))
            .filter_map(|request| request.header("authorization").map(str::to_owned))
            .next_back()
    };
    until(cx, |cx| {
        sources(&view, cx).contains(&"openrouter".to_owned())
            && key_of(&env).as_deref() == Some("Bearer sk-or-first")
    });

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
            && key_of(&env).as_deref() == Some("Bearer sk-or-second")
    });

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
fn additional_models_require_an_exact_openrouter_catalog_id(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    openrouter(&env);
    env.tokio
        .block_on(env.runtime().set_provider_key(
            &trama_runtime::auth::ProviderId::OpenRouter,
            "sk-openrouter-fixture",
        ))
        .unwrap();
    let (_window, cx) = env.open(cx);
    let (_, mut settings) = open_settings(cx);

    assert!(!shows(
        &mut settings,
        "additional-models-anthropic".to_owned()
    ));
    for model in ["", "MoonshotAI/kimi-k3"] {
        click(&mut settings, "additional-model-field-openrouter");
        settings.simulate_keystrokes("cmd-a");
        settings.simulate_input(model);
        settings.simulate_keystrokes("enter");
        assert!(
            shows(
                &mut settings,
                "additional-model-error-openrouter".to_owned()
            ),
            "{model}"
        );
        assert!(
            !fs::read_to_string(env.settings_file())
                .unwrap()
                .contains("custom_models")
        );
    }

    click(&mut settings, "additional-model-field-openrouter");
    settings.simulate_keystrokes("cmd-a");
    settings.simulate_input("moonshotai/kimi-k3");
    settings.simulate_keystrokes("enter");
    let added = "additional-model-remove-openrouter-moonshotai/kimi-k3";
    until(&mut settings, |cx| shows(cx, added.to_owned()));
    assert!(!shows(
        &mut settings,
        "additional-model-error-openrouter".to_owned()
    ));
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(
        file["model_picker"]["custom_models"],
        json!([{ "provider_id": "openrouter", "model_id": "moonshotai/kimi-k3" }])
    );

    click(&mut settings, added);
    until(&mut settings, |cx| !shows(cx, added.to_owned()));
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

/// Sets the text of a field of the open form.
fn type_in(
    page: &Entity<LlmProvidersPage>,
    cx: &mut VisualTestContext,
    field: impl Fn(&trama_app::llm_providers::custom::CustomForm) -> Entity<editor::Editor>,
    text: &str,
) {
    let editor = page.read_with(cx, |page, _| field(page.custom_form().unwrap()));
    let text = text.to_owned();
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.set_text(text, window, cx)));
}

fn add_custom_header(
    page: &Entity<LlmProvidersPage>,
    cx: &mut VisualTestContext,
    name: &str,
    value: &str,
) {
    click(cx, "add-custom-header");
    until(cx, |cx| shows(cx, "custom-header-name-0".to_owned()));
    type_in(page, cx, |form| form.headers[0].0.clone(), name);
    type_in(page, cx, |form| form.headers[0].1.clone(), value);
}

#[gpui::test]
fn a_custom_provider_from_a_preset_is_created_edited_and_removed(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.always(
        "GET",
        "/custom/models",
        Reply::json(200, json!({ "data": [{ "id": "my-model" }] })),
    );
    let (_window, view, cx) = opened(&env, cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);

    page.update_in(&mut settings, |page, window, cx| {
        page.open_custom_form(Some(trama_runtime::CustomPreset::LiteLlm), window, cx);
    });
    until(&mut settings, |cx| {
        shows(cx, "custom-provider-form".to_owned())
    });
    let filled = page.read_with(&settings, |page, cx| {
        let form = page.custom_form().unwrap();
        (form.name.read(cx).text(cx), form.url.read(cx).text(cx))
    });
    assert_eq!(
        filled,
        ("litellm".to_owned(), "http://localhost:4000".to_owned())
    );
    let url = format!("{}/custom", env.server.base_url());
    type_in(&page, &mut settings, |form| form.url.clone(), &url);
    type_in(
        &page,
        &mut settings,
        |form| form.key.clone(),
        "sk-custom-key",
    );
    click(&mut settings, "save-custom-provider");

    until(&mut settings, |cx| {
        shows(cx, "custom-provider-litellm".to_owned())
    });
    until(cx, |cx| sources(&view, cx).contains(&"litellm".to_owned()));
    let file = fs::read_to_string(env.settings_file()).unwrap();
    assert!(!file.contains("sk-custom"), "{file}");
    let written: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(
        written["providers"]["litellm"],
        json!({ "preset": "litellm", "base_url": url })
    );
    let listed_with = env
        .server
        .fixed_requests()
        .iter()
        .filter(|request| request.path.starts_with("/custom/models"))
        .filter_map(|request| request.header("authorization").map(str::to_owned))
        .next_back();
    assert_eq!(listed_with.as_deref(), Some("Bearer sk-custom-key"));

    let mut written = written;
    written["providers"]["litellm"]["prompt_cache"] = json!({"ttl": "5m"});
    fs::write(env.settings_file(), written.to_string()).unwrap();
    click(&mut settings, "edit-custom-provider-litellm");
    until(&mut settings, |cx| {
        shows(cx, "custom-provider-form".to_owned())
    });
    add_custom_header(&page, &mut settings, "x-litellm-session-id", "trama");
    page.update(&mut settings, |page, cx| {
        page.set_custom_mode(trama_app::llm_providers::custom::ApiMode::Responses, cx);
    });
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        !shows(cx, "custom-provider-form".to_owned())
    });
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(
        written["providers"]["litellm"],
        json!({ "api": "responses", "base_url": url,
                "prompt_cache": { "ttl": "5m" },
                "headers": { "x-litellm-session-id": "trama" } })
    );

    click(&mut settings, "remove-custom-provider-litellm");
    until(&mut settings, |cx| {
        !shows(cx, "custom-provider-litellm".to_owned())
    });
    until(cx, |cx| !sources(&view, cx).contains(&"litellm".to_owned()));
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert!(written["providers"].get("litellm").is_none());
    let stored = env.tokio.block_on(env.runtime().provider_key(
        &trama_runtime::auth::ProviderId::Custom("litellm".to_owned()),
    ));
    assert!(!stored.stored);
}

#[gpui::test]
fn changing_a_custom_url_without_a_key_requires_a_new_key(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let id = trama_runtime::auth::ProviderId::Custom("gateway".to_owned());
    env.tokio
        .block_on(env.runtime().set_provider_key(&id, "sk-old-endpoint"))
        .unwrap();
    let old_url = format!("{}/old", env.server.base_url());
    let new_url = format!("{}/new", env.server.base_url());
    fs::write(
        env.settings_file(),
        json!({ "providers": { "gateway": {
            "api": "chat_completions", "base_url": old_url
        } } })
        .to_string(),
    )
    .unwrap();
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    click(&mut settings, "edit-custom-provider-gateway");
    type_in(&page, &mut settings, |form| form.url.clone(), &new_url);
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        !shows(cx, "custom-provider-form".to_owned())
    });

    assert!(!env.tokio.block_on(env.runtime().provider_key(&id)).stored);
    until(&mut settings, |cx| {
        shows(cx, "custom-provider-key-required-gateway".to_owned())
    });
    let _ = env
        .tokio
        .block_on(env.runtime().provider_catalog())
        .unwrap();
    assert!(
        env.server
            .requests()
            .iter()
            .all(|request| !request.path.starts_with("/new/"))
    );
}

#[gpui::test]
fn the_custom_provider_form_displays_a_failed_key_write(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    page.update_in(&mut settings, |page, window, cx| {
        page.open_custom_form(None, window, cx);
    });
    type_in(&page, &mut settings, |form| form.name.clone(), "gateway");
    type_in(
        &page,
        &mut settings,
        |form| form.url.clone(),
        &env.server.base_url(),
    );
    type_in(
        &page,
        &mut settings,
        |form| form.key.clone(),
        "sk-fixture-only",
    );
    env.keys.fail_with("fixture refused to write the key");
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        shows(cx, "custom-provider-error".to_owned())
    });
    let message = page.read_with(&settings, |page, _| {
        page.custom_form().unwrap().error.clone().unwrap()
    });
    assert!(message.contains("fixture refused to write the key"));
    let written = fs::read_to_string(env.settings_file()).unwrap();
    assert!(written.contains("gateway"));
    assert!(!written.contains("sk-fixture-only"));
}

#[gpui::test]
fn the_custom_provider_form_checks_what_it_saves(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    let error = |cx: &mut VisualTestContext| {
        page.read_with(cx, |page, _| {
            page.custom_form()
                .and_then(|form| form.error.clone())
                .map(|error| error.to_string())
        })
    };

    page.update_in(&mut settings, |page, window, cx| {
        page.open_custom_form(None, window, cx);
    });
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        error(cx).as_deref() == Some("Enter a provider name.")
    });

    type_in(&page, &mut settings, |form| form.name.clone(), "anthropic");
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        error(cx).is_some_and(|error| error.starts_with("Use letters"))
    });

    type_in(&page, &mut settings, |form| form.name.clone(), "mine");
    type_in(
        &page,
        &mut settings,
        |form| form.url.clone(),
        "https://user:fake-fixture@example.com",
    );
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        error(cx).as_deref() == Some("Enter a valid HTTP or HTTPS base URL.")
    });

    type_in(
        &page,
        &mut settings,
        |form| form.url.clone(),
        &env.server.base_url(),
    );
    add_custom_header(&page, &mut settings, "Authorization", "Bearer fake-fixture");
    click(&mut settings, "save-custom-provider");
    until(&mut settings, |cx| {
        error(cx).as_deref() == Some("Use the API Key field to save credentials.")
    });
    click(&mut settings, "cancel-custom-provider");
    until(&mut settings, |cx| {
        !shows(cx, "custom-provider-form".to_owned())
    });
    assert!(
        !fs::read_to_string(env.settings_file())
            .unwrap_or_default()
            .contains("mine")
    );
}

/// The fake Claude Agent's process that only answers its login, in `state`.
fn login(state: &str) -> Vec<serde_json::Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}, "auth": {"status": {}}},
        }}),
        json!({"expect": "auth/status"}),
        json!({"reply": {"state": state}}),
    ]
}

#[gpui::test]
fn agent_connections_turn_an_agent_on_and_refresh_its_account(cx: &mut gpui::TestAppContext) {
    use trama_app::llm_providers::agents::{INTEGRATION_OFF, status};
    use trama_runtime::LoginState;

    let agent = crate::common::agent::FakeAgent::launches(vec![
        login("unauthenticated"),
        login("authenticated"),
    ]);
    let env = Env::with_agent_off(&agent);
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    let claude = |cx: &VisualTestContext| {
        page.read_with(cx, |page, _| {
            page.agent_states()
                .iter()
                .find(|state| state.id == "claude-agent")
                .cloned()
                .unwrap()
        })
    };
    for id in [
        "claude-agent",
        "codex-acp",
        "gemini",
        "antigravity-acp",
        "kimi-code",
        "grok-build",
    ] {
        assert!(shows(&mut settings, format!("agent-row-{id}")), "{id}");
    }
    assert!(!claude(&settings).enabled);
    assert_eq!(status(&claude(&settings)), INTEGRATION_OFF);

    click(&mut settings, "agent-switch-claude-agent");

    until(&mut settings, |cx| {
        claude(cx).login == LoginState::SignedOut
    });
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(written["agents"]["claude-agent"]["enabled"], json!(true));
    // Signed out, the agent offers its "Sign In" (L194).
    assert!(shows(
        &mut settings,
        "agent-sign-in-claude-agent".to_owned()
    ));

    click(&mut settings, "agent-refresh-claude-agent");
    until(&mut settings, |cx| claude(cx).login == LoginState::SignedIn);
    assert_eq!(status(&claude(&settings)), "Account: signed in");

    click(&mut settings, "agent-switch-claude-agent");
    until(&mut settings, |cx| !claude(cx).enabled);
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(written["agents"]["claude-agent"]["enabled"], json!(false));
}

#[gpui::test]
fn agent_connections_shows_a_declared_agent_without_account_controls(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    fs::write(
        env.settings_file(),
        json!({
            "agents": { "declared": { "command": "/not-run-by-the-test", "enabled": false } }
        })
        .to_string(),
    )
    .unwrap();
    let (_window, cx) = env.open(cx);
    let (_, mut settings) = open_settings(cx);
    assert!(shows(&mut settings, "agent-status-declared".to_owned()));
    assert!(!shows(&mut settings, "agent-refresh-declared".to_owned()));
    assert!(!shows(&mut settings, "agent-sign-in-declared".to_owned()));
}

#[gpui::test]
fn agent_connections_shows_and_updates_the_last_local_probe(cx: &mut gpui::TestAppContext) {
    let env = Env::with(|options| options.with_local_model_servers(true));
    let port = url::Url::parse(&env.server.base_url())
        .unwrap()
        .port()
        .unwrap();
    fs::write(
        env.settings_file(),
        json!({
            "local_models": { "ollama_port": port, "lm_studio_port": port }
        })
        .to_string(),
    )
    .unwrap();
    env.server.always(
        "GET",
        "/api/version",
        Reply::json(200, json!({"version":"0.7.0"})),
    );
    env.server
        .always("GET", "/api/tags", Reply::json(200, json!({"models":[]})));
    env.server
        .always("GET", "/api/v1/models", Reply::json(503, json!({})));
    let (_window, cx) = env.open(cx);
    let (_, mut settings) = open_settings(cx);

    env.tokio.block_on(env.runtime().detect_agents());
    settings.run_until_parked();
    assert!(shows(
        &mut settings,
        "agent-local-responding-ollama".to_owned()
    ));
    assert!(shows(
        &mut settings,
        "agent-local-no-response-lm-studio".to_owned()
    ));

    env.server
        .always("GET", "/api/version", Reply::json(503, json!({})));
    let thread = env
        .tokio
        .block_on(env.runtime().create_thread_without_project())
        .unwrap();
    env.tokio
        .block_on(env.runtime().reprobe_local_servers(thread.id));
    until(&mut settings, |cx| {
        shows(cx, "agent-local-no-response-ollama".to_owned())
    });
}

#[gpui::test]
fn the_openrouter_and_copilot_fields_go_to_their_provider_settings(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    let written = |env: &Env| -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap_or_default())
            .unwrap_or_default()
    };

    click(&mut settings, "openrouter-allowed-providers-field");
    settings.simulate_input(" deepinfra, ,fireworks ");
    settings.simulate_keystrokes("enter");
    until(&mut settings, |_| {
        written(&env)["providers"]["openrouter"]["allowed_providers"]
            == json!(["deepinfra", "fireworks"])
    });

    page.update(&mut settings, |page, cx| {
        page.set_provider_order(Some("throughput"), cx);
    });
    assert_eq!(
        written(&env)["providers"]["openrouter"]["provider_order"],
        json!("throughput")
    );
    page.update(&mut settings, |page, cx| page.set_provider_order(None, cx));
    assert!(
        written(&env)["providers"]["openrouter"]
            .get("provider_order")
            .is_none()
    );

    click(&mut settings, "copilot-github-url-field");
    settings.simulate_input("https://github.example.com");
    click(&mut settings, "copilot-github-url-save");
    until(&mut settings, |_| {
        written(&env)["providers"]["copilot"]["github_url"] == json!("https://github.example.com")
    });
    page.update_in(&mut settings, |page, window, cx| {
        page.fields()
            .github
            .update(cx, |field, cx| field.set_text("", window, cx));
        page.save_github_url(cx);
    });
    assert!(
        written(&env)["providers"].get("copilot").is_none(),
        "blank is github.com"
    );
}

/// The fake Claude Agent's process that offers its login in a terminal.
fn offers_terminal_login() -> Vec<serde_json::Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}, "auth": {"status": {}}},
            "authMethods": [{
                "type": "terminal", "methodId": "claude-login", "name": "Log in",
                "args": ["--login"],
            }],
        }}),
    ]
}

#[gpui::test]
fn sign_in_runs_the_agents_login_in_a_terminal_and_checks_the_account_again(
    cx: &mut gpui::TestAppContext,
) {
    use trama_runtime::LoginState;

    let done = tempfile::tempdir().unwrap();
    let signed = done.path().join("signed-in");
    let agent = crate::common::agent::FakeAgent::launches(vec![
        offers_terminal_login(),
        // The login in the terminal ends when the test lets it.
        vec![json!({"wait_for_file": signed}), json!({"exit": 0})],
        login("authenticated"),
    ]);
    let env = Env::with_agent(&agent);
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    let claude = |cx: &VisualTestContext| {
        page.read_with(cx, |page, _| {
            page.agent_states()
                .iter()
                .find(|state| state.id == "claude-agent")
                .cloned()
                .unwrap()
        })
    };
    assert!(claude(&settings).enabled);

    click(&mut settings, "agent-sign-in-claude-agent");

    until(&mut settings, |cx| {
        shows(cx, "agent-sign-in-terminal-claude-agent".to_owned())
    });
    fs::write(&signed, "").unwrap();
    until(&mut settings, |cx| claude(cx).login == LoginState::SignedIn);
    until(&mut settings, |cx| {
        !shows(cx, "agent-sign-in-terminal-claude-agent".to_owned())
    });
}

#[gpui::test]
fn a_sign_in_that_does_not_finish_tells_why_until_it_is_closed(cx: &mut gpui::TestAppContext) {
    let agent = crate::common::agent::FakeAgent::launches(vec![
        offers_terminal_login(),
        vec![json!({"exit": 3})],
        login("unauthenticated"),
    ]);
    let env = Env::with_agent(&agent);
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);

    click(&mut settings, "agent-sign-in-claude-agent");

    until(&mut settings, |cx| {
        shows(cx, "agent-sign-in-error".to_owned())
    });
    let failure = page.read_with(&settings, |page, _| {
        page.agent_sign_in()
            .and_then(|sign_in| sign_in.failure.clone())
    });
    assert_eq!(
        failure.as_deref(),
        Some("The sign-in didn't finish: the login exited with code 3")
    );
    let title = page.read_with(&settings, |page, _| {
        page.agent_sign_in().map(|sign_in| sign_in.title.clone())
    });
    assert_eq!(
        title.as_deref(),
        Some("Signing in to Claude Agent with Log in")
    );
    click(&mut settings, "close-agent-sign-in");
    until(&mut settings, |cx| {
        !shows(cx, "agent-sign-in-terminal-claude-agent".to_owned())
    });
    assert!(shows(
        &mut settings,
        "agent-sign-in-claude-agent".to_owned()
    ));
}

#[gpui::test]
fn closing_settings_disposes_of_its_agent_sign_in(cx: &mut gpui::TestAppContext) {
    let blocked = tempfile::tempdir().unwrap();
    let agent = crate::common::agent::FakeAgent::launches(vec![
        offers_terminal_login(),
        vec![json!({"wait_for_file": blocked.path().join("never")})],
        login("unauthenticated"),
    ]);
    let env = Env::with_agent(&agent);
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    click(&mut settings, "agent-sign-in-claude-agent");
    until(&mut settings, |cx| {
        shows(cx, "agent-sign-in-terminal-claude-agent".to_owned())
    });
    let (runtime, id) = page(handle, &settings).read_with(&settings, |page, cx| {
        let terminal = page.agent_sign_in().unwrap().terminal.read(cx);
        (page.host().runtime().clone(), terminal.id())
    });
    assert!(runtime.terminal_output(id).is_some());

    settings.simulate_keystrokes("escape");
    until(cx, |cx| {
        cx.update(|_, cx| settings_window::current(cx).is_none())
    });
    assert!(runtime.terminal_output(id).is_none());
}

#[gpui::test]
fn the_fast_model_of_a_provider_is_kept_in_its_roles(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    two_models(&env);
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    let label =
        |cx: &VisualTestContext| page.read_with(cx, |page, _| page.fast_model_label("anthropic"));
    let written = |env: &Env| -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap_or_default())
            .unwrap_or_default()
    };
    assert!(!shows(&mut settings, "fast-model-anthropic".to_owned()));
    assert_eq!(label(&settings), "Unavailable");

    click(&mut settings, "model-preferences-anthropic");
    until(&mut settings, |cx| {
        shows(cx, "fast-model-anthropic".to_owned())
    });
    click(&mut settings, "fast-model-anthropic");

    page.update(&mut settings, |page, cx| {
        page.set_fast_model("anthropic", Some("claude-haiku-4-5"), cx);
    });
    assert_eq!(
        written(&env)["model_preferences"]["provider_roles"]["anthropic"]["fast"],
        json!("claude-haiku-4-5")
    );
    assert_eq!(
        label(&settings),
        "Nome de claude-haiku-4-5",
        "the catalog's name"
    );
    page.update(&mut settings, |page, cx| {
        page.set_fast_model("anthropic", Some("parent_model"), cx);
    });
    assert_eq!(label(&settings), "Parent Model");
    page.update(&mut settings, |page, cx| {
        page.set_fast_model("anthropic", Some("global"), cx);
    });
    assert_eq!(label(&settings), "Global");
    page.update(&mut settings, |page, cx| {
        page.set_fast_model("anthropic", None, cx);
    });
    assert!(
        written(&env)["model_preferences"]["provider_roles"]["anthropic"]
            .get("fast")
            .is_none()
    );
}

#[gpui::test]
fn an_agent_that_cannot_start_tells_why_once_even_after_a_sign_in(cx: &mut gpui::TestAppContext) {
    use trama_app::llm_providers::agents::status;
    use trama_runtime::LoginState;

    let agent = crate::common::agent::FakeAgent::launches(vec![
        vec![json!({"exit": 1})],
        vec![json!({"exit": 1})],
        vec![json!({"exit": 1})],
        vec![json!({"exit": 1})],
    ]);
    let env = Env::with_agent(&agent);
    let (_window, cx) = env.open(cx);
    let (handle, mut settings) = open_settings(cx);
    let page = page(handle, &settings);
    let claude = |cx: &VisualTestContext| {
        page.read_with(cx, |page, _| {
            page.agent_states()
                .iter()
                .find(|state| state.id == "claude-agent")
                .cloned()
                .unwrap()
        })
    };
    click(&mut settings, "agent-refresh-claude-agent");
    until(&mut settings, |cx| {
        matches!(claude(cx).login, LoginState::Failed { .. })
    });

    click(&mut settings, "agent-sign-in-claude-agent");
    until(&mut settings, |cx| {
        page.read_with(cx, |page, _| page.agent_error().is_some())
    });

    let shown = status(&claude(&settings));
    assert!(
        shown.starts_with("Claude Agent couldn't start: "),
        "{shown}"
    );
    assert!(
        !shown.contains("couldn't start: Claude Agent couldn't start"),
        "{shown}"
    );
    assert!(
        !shows(&mut settings, "agent-error-claude-agent".to_owned()),
        "the same failure is not shown twice"
    );
}
