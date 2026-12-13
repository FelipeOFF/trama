//! The selectors of the composer's footer (#183, L182 to L185) in the GPUI test context, with the
//! runtime inside the app over the fake provider.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Focusable as _, Modifiers, VisualTestContext};
use serde_json::json;
use trama_app::ThreadView;
use trama_app::thread_view::SourceKey;

use crate::common::server::Ending;
use crate::common::{Env, Reply, answer, anthropic, bounds, open_thread, shows, until};

fn click(cx: &mut VisualTestContext, selector: &str) {
    let selector = Box::leak(selector.to_owned().into_boxed_str());
    let mut target = None;
    until(cx, |cx| {
        target = cx.debug_bounds(selector);
        target.is_some()
    });
    cx.simulate_click(target.unwrap().center(), Modifiers::none());
}

/// The catalog with two models of Anthropic.
fn two_models(env: &Env) {
    env.server.always(
        "GET",
        "/v1/models",
        anthropic::listing(vec![
            anthropic::listed("claude-opus-5-5", 32_000),
            anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
}

/// A thread answered on Anthropic's Opus, asked for, open, with its selector showing the model.
fn opened<'a>(
    env: &Env,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<ThreadView>, &'a mut VisualTestContext) {
    let handle = env.start_prompt(
        env.project(),
        trama_runtime::Prompt::text("Check the build").with_model(trama_runtime::ModelSpec::new(
            "anthropic",
            "claude-opus-5-5",
        )),
    );
    let thread = handle.thread();
    env.finish(handle);
    open_answered(env, cx, thread)
}

/// The thread open, with its selector showing Opus.
fn open_answered<'a>(
    env: &Env,
    cx: &'a mut gpui::TestAppContext,
    thread: trama_core::ThreadId,
) -> (Entity<ThreadView>, &'a mut VisualTestContext) {
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });
    (view, cx)
}

fn settings(env: &Env) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(env.settings_file()).unwrap_or_default())
        .unwrap_or_default()
}

/// The port of the fake server, where a fake Ollama answers too.
fn port(env: &Env) -> u16 {
    env.server
        .base_url()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

/// A port on `localhost` where nothing listens.
fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// A fake Ollama with one model, on the fake server.
fn ollama(env: &Env) {
    env.server.always(
        "GET",
        "/api/version",
        Reply::json(200, json!({"version": "0.13.1"})),
    );
    env.server.always(
        "GET",
        "/api/tags",
        Reply::json(
            200,
            json!({"models": [{
                "name": "llama3.2:latest",
                "model": "llama3.2:latest",
                "modified_at": "2026-12-01T10:00:00Z",
                "size": 2_019_393_189_u64,
                "digest": "a80c4f17acd55265feec403c7aef86be0c25983ab279d83f3bcd3abbcb5b8b72",
                "details": {"format": "gguf", "family": "llama", "parameter_size": "3.2B"}
            }]}),
        ),
    );
    env.server.always(
        "POST",
        "/api/show",
        Reply::json(200, json!({"capabilities": ["completion"]})),
    );
}

fn model_menu_open(view: &gpui::Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, _| view.model_menu_open())
}

fn open_native_picker(view: &Entity<ThreadView>, cx: &mut VisualTestContext) {
    let loads = |cx: &VisualTestContext| {
        view.read_with(cx, |view, cx| view.store().read(cx).catalog_loads())
    };
    let previous = loads(cx);
    cx.simulate_keystrokes("cmd-alt-/");
    // Default can arrive after the catalog and move rows that already had bounds.
    until(cx, |cx| {
        loads(cx) > previous && shows(cx, "model-default".to_owned())
    });
}

#[gpui::test]
fn each_opening_of_the_selector_probes_the_local_servers_again(cx: &mut gpui::TestAppContext) {
    let env = Env::with(|options| options.with_local_model_servers(true));
    std::fs::write(
        env.settings_file(),
        json!({"local_models": {
            "ollama_port": port(&env),
            "lm_studio_port": closed_port(),
            "probe_timeout_ms": 60_000,
        }})
        .to_string(),
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "model-selector".to_owned()));

    ollama(&env);
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| shows(cx, "model-source-ollama".to_owned()));

    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| !model_menu_open(&view, cx));
    let probes = || {
        env.server
            .fixed_requests()
            .iter()
            .filter(|request| request.path == "/api/version")
            .count()
    };
    let previous = probes();
    env.server.always(
        "GET",
        "/api/version",
        Reply::text(200, "").ending(Ending::Hang),
    );
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |_| probes() > previous);
    until(cx, |cx| shows(cx, "model-source-ollama".to_owned()));
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| !model_menu_open(&view, cx));
    ollama(&env);
    env.server
        .always("GET", "/api/tags", Reply::text(503, "stopping"));
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| !shows(cx, "model-source-ollama".to_owned()));
    until(cx, |cx| shows(cx, "model-source-anthropic".to_owned()));
}

#[gpui::test]
fn the_picker_has_the_sources_on_the_left_and_the_models_of_the_chosen_one_on_the_right(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    two_models(&env);
    env.server.reply(answer("Done."));
    let (view, cx) = opened(&env, cx);

    open_native_picker(&view, cx);
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-haiku-4-5".to_owned())
    });
    // The bar names the model as the catalog does.
    let label = view.read_with(cx, |view, cx| view.store().read(cx).model_label());
    assert_eq!(label, "Nome de claude-opus-5-5");
    for selector in [
        "model-picker-sources",
        "model-group-native",
        "model-source-favorites",
        "model-source-anthropic",
        "model-section-models",
        "model-anthropic/claude-opus-5-5-star",
    ] {
        until(cx, |cx| shows(cx, selector.to_owned()));
    }
    let picker = |view: &Entity<ThreadView>, cx: &VisualTestContext| {
        view.read_with(cx, |view, _| view.model_picker()).unwrap()
    };
    assert_eq!(
        picker(&view, cx).read_with(cx, |picker, _| picker.source().cloned()),
        Some(SourceKey::Source("anthropic".to_owned()))
    );

    // "Favorites" lists no model yet.
    click(cx, "model-source-favorites");
    until(cx, |cx| shows(cx, "model-no-favorites".to_owned()));
    assert!(!shows(cx, "model-anthropic/claude-haiku-4-5".to_owned()));

    // ⇥ moves the focus to the sources' search, which filters the sources.
    cx.simulate_keystrokes("tab");
    assert_eq!(
        picker(&view, cx).read_with(cx, |picker, _| picker.pane()),
        trama_app::thread_view::PickerPane::Sources
    );
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(
        picker(&view, cx).read_with(cx, |picker, _| picker.pane()),
        trama_app::thread_view::PickerPane::Models
    );
    cx.simulate_keystrokes("shift-tab");
    cx.simulate_input("anthr");
    until(cx, |cx| !shows(cx, "model-source-favorites".to_owned()));
    until(cx, |cx| shows(cx, "model-source-anthropic".to_owned()));
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-haiku-4-5".to_owned())
    });
    cx.simulate_keystrokes("down enter");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
    });
    assert!(!view.read_with(cx, |view, _| view.model_menu_open()));
}

#[gpui::test]
fn the_star_keeps_a_favorite_and_alt_tab_cycles_the_favorites(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    two_models(&env);
    env.server.reply(answer("Done."));
    let (view, cx) = opened(&env, cx);

    open_native_picker(&view, cx);
    click(cx, "model-anthropic/claude-haiku-4-5-star");
    until(cx, |cx| {
        shows(cx, "model-favorite-anthropic/claude-haiku-4-5".to_owned())
    });
    click(cx, "model-anthropic/claude-opus-5-5-star");
    until(cx, |cx| {
        shows(cx, "model-favorite-anthropic/claude-opus-5-5".to_owned())
    });
    assert_eq!(
        settings(&env)["model_picker"]["favorites"],
        json!([
            {"provider_id": "anthropic", "model_id": "claude-haiku-4-5"},
            {"provider_id": "anthropic", "model_id": "claude-opus-5-5"},
        ])
    );
    // Starring does not choose the model, and the picker stays open.
    assert!(view.read_with(cx, |view, _| view.model_menu_open()));
    click(cx, "model-source-favorites");
    until(cx, |cx| shows(cx, "model-section-favorites".to_owned()));
    assert!(!shows(cx, "model-section-models".to_owned()));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| {
        !view.read_with(cx, |view, _| view.model_menu_open())
    });

    // ⌥⇥ goes from the current model to the next favorite, and back to the first after the last.
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |_, window, cx| {
        window.focus(&editor.focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("alt-tab");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
    });
    cx.simulate_keystrokes("alt-tab");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });

    // Taking the star away takes the model out of the favorites.
    open_native_picker(&view, cx);
    click(cx, "model-source-anthropic");
    click(cx, "model-anthropic/claude-haiku-4-5-star");
    until(cx, |cx| {
        !shows(cx, "model-favorite-anthropic/claude-haiku-4-5".to_owned())
    });
    assert_eq!(
        settings(&env)["model_picker"]["favorites"],
        json!([{"provider_id": "anthropic", "model_id": "claude-opus-5-5"}])
    );
}

#[gpui::test]
fn cmd_b_collapses_the_sources_and_the_layout_is_remembered(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    two_models(&env);
    env.server.reply(answer("Done."));
    let (view, cx) = opened(&env, cx);

    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| shows(cx, "model-picker-sources".to_owned()));
    cx.simulate_keystrokes("cmd-b");
    until(cx, |cx| !shows(cx, "model-picker-sources".to_owned()));
    // Collapsed, the models list under the name of their source. Each source
    // loads on its own, so the header can paint before its models arrive.
    until(cx, |cx| shows(cx, "model-header-anthropic".to_owned()));
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-opus-5-5".to_owned())
    });
    assert_eq!(
        settings(&env)["model_picker"]["sources_collapsed"],
        json!(true)
    );
    cx.simulate_keystrokes("escape");
    until(cx, |cx| {
        !view.read_with(cx, |view, _| view.model_menu_open())
    });

    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| shows(cx, "model-header-anthropic".to_owned()));
    assert!(!shows(cx, "model-picker-sources".to_owned()));
    cx.simulate_keystrokes("cmd-b");
    until(cx, |cx| shows(cx, "model-picker-sources".to_owned()));
    assert_eq!(
        settings(&env)["model_picker"]["sources_collapsed"],
        json!(false)
    );
}

/// Opus with the five levels of effort, and Haiku without levels.
fn thinking_models(env: &Env) {
    env.server.always(
        "GET",
        "/v1/models",
        anthropic::listing(vec![
            anthropic::listed_thinking(
                "claude-opus-5-5",
                32_000,
                &["low", "medium", "high", "xhigh", "max"],
            ),
            anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
}

#[gpui::test]
fn the_effort_menu_lists_the_levels_of_the_model_and_the_choice_runs_the_next_turn(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    thinking_models(&env);
    env.server.reply(answer("Done."));
    let (view, cx) = opened(&env, cx);
    until(cx, |cx| shows(cx, "effort-selector-Default".to_owned()));

    click(cx, "effort-selector");
    until(cx, |cx| shows(cx, "thinking-effort-menu".to_owned()));
    for level in ["default", "low", "medium", "high", "xhigh", "max"] {
        until(cx, |cx| shows(cx, format!("effort-{level}")));
    }
    assert!(!shows(cx, "effort-minimal".to_owned()));
    until(cx, |cx| shows(cx, "effort-default-check".to_owned()));
    click(cx, "effort-high");
    until(cx, |cx| shows(cx, "effort-selector-High".to_owned()));
    assert!(!view.read_with(cx, |view, _| view.effort_menu_open()));

    // ⌃' goes to the next level, and back to "Default" after the last.
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |_, window, cx| {
        window.focus(&editor.focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("ctrl-'");
    until(cx, |cx| shows(cx, "effort-selector-Xhigh".to_owned()));
    cx.simulate_keystrokes("ctrl-' ctrl-'");
    until(cx, |cx| shows(cx, "effort-selector-Default".to_owned()));
    // ⌘⌥' opens the menu.
    cx.simulate_keystrokes("cmd-alt-'");
    until(cx, |cx| shows(cx, "thinking-effort-menu".to_owned()));
    click(cx, "effort-max");
    until(cx, |cx| shows(cx, "effort-selector-Max".to_owned()));

    open_native_picker(&view, cx);
    click(cx, "model-anthropic/claude-opus-5-5");
    until(cx, |cx| shows(cx, "effort-selector-Max".to_owned()));

    env.server.reply(answer("Done again."));
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Think hard", window, cx);
        view.send(window, cx);
    });
    until(cx, |_| {
        env.server.requests().iter().any(|request| {
            request.path.starts_with("/v1/messages")
                && request.json()["output_config"]["effort"] == "max"
        })
    });

    // A model without levels has no chip.
    open_native_picker(&view, cx);
    click(cx, "model-anthropic/claude-haiku-4-5");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
            && !shows(cx, "effort-selector".to_owned())
    });
    // Choosing Opus again brings back the level from before Haiku.
    open_native_picker(&view, cx);
    click(cx, "model-anthropic/claude-opus-5-5");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
            && shows(cx, "effort-selector".to_owned())
    });
    until(cx, |cx| shows(cx, "effort-selector-Max".to_owned()));
}

/// The Claude Agent's steps up to the end of one turn, with its mode, thinking level and other
/// options, as prints 37 to 39; the process then waits, with the session open.
fn agent_with_options() -> crate::common::agent::FakeAgent {
    let mut options = json!([
        {"configId": "model", "name": "Model", "category": "model", "type": "select",
         "currentValue": "default", "options": [{"value": "default", "name": "Default"}]},
        {"configId": "mode", "name": "Mode", "category": "mode", "type": "select",
         "currentValue": "default", "options": [
            {"value": "default", "name": "Manual", "description": "Always ask before making changes"},
            {"value": "plan", "name": "Plan", "description": "Create a plan before making changes"},
        ]},
        {"configId": "effort", "name": "Effort", "category": "thought_level", "type": "select",
         "currentValue": "default", "options": [
            {"value": "default", "name": "Default"},
            {"value": "high", "name": "High"},
        ]},
        {"configId": "ultracode", "name": "Ultracode", "type": "boolean", "currentValue": false,
         "description": "Dynamic workflows on every task, at any effort level"},
        {"configId": "persona", "name": "Main-thread agent persona", "type": "select",
         "currentValue": "default", "options": [{"groupId": "agent", "name": "Agent", "options": [
            {"value": "default", "name": "Default", "description": "Standard Claude Code agent"},
            {"value": "reviewer", "name": "reviewer", "description": "Reviews the changes"},
         ]}]},
    ]);
    let mut steps = vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}},
        }}),
        json!({"expect": "session/new"}),
        json!({"reply": {"sessionId": "sess-1", "configOptions": options}}),
        json!({"expect": "session/prompt"}),
        json!({"reply": {"messageId": "person-1"}}),
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
            "update": {"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}}}}),
    ];
    for (index, value) in [
        (1, json!("plan")),
        (2, json!("high")),
        (3, json!(true)),
        (4, json!("reviewer")),
    ] {
        options[index]["currentValue"] = value;
        steps.push(json!({"expect": "session/set_config_option"}));
        steps.push(json!({"reply": {"configOptions": options}}));
    }
    steps.push(json!({"expect": "session/close"}));
    crate::common::agent::FakeAgent::new(steps)
}

#[gpui::test]
fn the_agent_has_its_mode_thinking_level_and_options_in_the_footer(cx: &mut gpui::TestAppContext) {
    let agent = agent_with_options();
    let env = Env::with_agent(&agent);
    let handle = env.start_prompt(
        env.project(),
        trama_runtime::Prompt::text("Plan it")
            .with_model(trama_runtime::ModelSpec::new("claude-agent", "default")),
    );
    let thread = handle.thread();
    env.finish(handle);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "agent-mode-trigger-Manual".to_owned()));
    until(cx, |cx| shows(cx, "effort-selector-Default".to_owned()));
    until(cx, |cx| shows(cx, "agent-options-chip".to_owned()));
    // The footer's order: the options, the mode, the effort and the model.
    let left =
        |cx: &mut VisualTestContext, selector: &str| bounds(cx, selector.to_owned()).origin.x;
    assert!(left(cx, "agent-options-trigger") < left(cx, "agent-mode-trigger"));
    assert!(left(cx, "agent-mode-trigger") < left(cx, "effort-selector"));
    assert!(left(cx, "effort-selector") < left(cx, "model-selector"));

    click(cx, "agent-mode-trigger");
    until(cx, |cx| shows(cx, "agent-mode-selector".to_owned()));
    until(cx, |cx| {
        shows(cx, "agent-mode-selector-default-check".to_owned())
    });
    click(cx, "agent-mode-selector-plan");
    until(cx, |cx| shows(cx, "agent-mode-trigger-Plan".to_owned()));

    click(cx, "effort-selector");
    until(cx, |cx| shows(cx, "thinking-effort-menu-high".to_owned()));
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |_, window, cx| {
        window.focus(&editor.focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("ctrl-'");
    until(cx, |cx| shows(cx, "effort-selector-High".to_owned()));

    click(cx, "agent-options-trigger");
    until(cx, |cx| shows(cx, "agent-options-menu".to_owned()));
    until(cx, |cx| {
        shows(cx, "agent-option-persona-group-agent".to_owned())
    });
    until(cx, |cx| {
        shows(cx, "agent-option-persona-default-check".to_owned())
    });
    until(cx, |cx| {
        shows(cx, "agent-option-persona-reviewer".to_owned())
    });
    assert!(!shows(cx, "agent-option-ultracode-check".to_owned()));
    click(cx, "agent-option-ultracode");
    until(cx, |cx| !shows(cx, "agent-options-menu".to_owned()));
    click(cx, "agent-options-trigger");
    until(cx, |cx| {
        shows(cx, "agent-option-ultracode-check".to_owned())
    });
    click(cx, "agent-option-persona-reviewer");
    until(cx, |cx| !shows(cx, "agent-options-menu".to_owned()));
    click(cx, "agent-options-trigger");
    until(cx, |cx| {
        shows(cx, "agent-option-persona-reviewer-check".to_owned())
    });
    until(cx, |_| {
        let db = trama_db::Db::open(
            &env.runtime().instance().database(),
            trama_core::SystemClock,
        )
        .unwrap();
        db.agent_options(thread, "claude-agent").unwrap().len() == 4
    });
}

/// How many requests of a turn ran on `model`.
fn turns_on(env: &Env, model: &str) -> usize {
    env.server
        .requests()
        .iter()
        .filter(|request| {
            request.path.starts_with("/v1/messages")
                && !crate::common::server::is_title_request(request)
                && !crate::common::server::is_turn_summary_request(request)
                && request.json()["model"] == model
        })
        .count()
}

fn send(view: &Entity<ThreadView>, cx: &mut VisualTestContext, text: &str) {
    view.update_in(cx, |view, window, cx| {
        view.set_draft(text, window, cx);
        view.send(window, cx);
    });
}

#[gpui::test]
fn the_default_row_puts_the_thread_on_the_default_model_which_follows_the_setting(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    two_models(&env);
    for _ in 0..3 {
        env.server.reply(answer("Done."));
    }
    let (view, cx) = opened(&env, cx);
    std::fs::write(
        env.settings_file(),
        json!({"model": "anthropic/claude-haiku-4-5"}).to_string(),
    )
    .unwrap();

    // The row names the model the default resolves to now; the thread has its own model.
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(
            cx,
            "model-default-detail-anthropic/claude-haiku-4-5".to_owned(),
        )
    });
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-opus-5-5-check".to_owned())
    });
    assert!(!shows(cx, "model-default-check".to_owned()));
    click(cx, "model-default");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
    });
    assert!(!model_menu_open(&view, cx));
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| shows(cx, "model-default-check".to_owned()));
    assert!(!shows(
        cx,
        "model-anthropic/claude-haiku-4-5-check".to_owned()
    ));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !model_menu_open(&view, cx));

    // The next turn runs on the default.
    send(&view, cx, "On the default");
    until(cx, |_| turns_on(&env, "claude-haiku-4-5") > 0);

    // The thread follows the setting when it changes.
    std::fs::write(
        env.settings_file(),
        json!({"model": "anthropic/claude-opus-5-5"}).to_string(),
    )
    .unwrap();
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(
            cx,
            "model-default-detail-anthropic/claude-opus-5-5".to_owned(),
        ) && shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });
    until(cx, |cx| shows(cx, "model-default-check".to_owned()));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !model_menu_open(&view, cx));
    let before = turns_on(&env, "claude-opus-5-5");
    send(&view, cx, "Still on the default");
    until(cx, |_| turns_on(&env, "claude-opus-5-5") > before);
}

#[gpui::test]
fn an_effort_chosen_on_the_default_keeps_the_thread_on_it_for_the_model_it_resolves_to(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    thinking_models(&env);
    for _ in 0..3 {
        env.server.reply(answer("Done."));
    }
    let thread = env.answered("Check the build");
    let (view, cx) = open_answered(&env, cx, thread);

    // A new thread is on the default, and a level keeps it there.
    click(cx, "effort-selector");
    until(cx, |cx| shows(cx, "thinking-effort-menu".to_owned()));
    click(cx, "effort-max");
    until(cx, |cx| shows(cx, "effort-selector-Max".to_owned()));
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |_, window, cx| {
        window.focus(&editor.focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| shows(cx, "model-default-check".to_owned()));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !model_menu_open(&view, cx));
    send(&view, cx, "Think hard");
    until(cx, |_| {
        env.server.requests().iter().any(|request| {
            request.path.starts_with("/v1/messages")
                && request.json()["model"] == "claude-opus-5-5"
                && request.json()["output_config"]["effort"] == "max"
        })
    });

    // A default without the level runs on its own effort, still on the default.
    std::fs::write(
        env.settings_file(),
        json!({"model": "anthropic/claude-haiku-4-5"}).to_string(),
    )
    .unwrap();
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
            && shows(cx, "model-default-check".to_owned())
    });
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !model_menu_open(&view, cx));
    send(&view, cx, "Now on Haiku");
    until(cx, |_| turns_on(&env, "claude-haiku-4-5") > 0);
    let haiku = env
        .server
        .requests()
        .into_iter()
        .find(|request| {
            request.path.starts_with("/v1/messages")
                && request.json()["model"] == "claude-haiku-4-5"
        })
        .unwrap();
    assert!(haiku.json().get("output_config").is_none());
}

#[gpui::test]
fn the_default_row_heads_the_first_native_source_for_an_absent_source_or_an_agent(
    cx: &mut gpui::TestAppContext,
) {
    let agent = agent_with_options();
    let env = Env::with_agent(&agent);
    two_models(&env);
    env.server.reply(answer("Done."));
    let (view, cx) = opened(&env, cx);
    for default in ["openai/gpt-5.5", "claude-agent/default"] {
        std::fs::write(env.settings_file(), json!({"model": default}).to_string()).unwrap();

        cx.simulate_keystrokes("cmd-alt-/");
        click(cx, "model-source-anthropic");
        until(cx, |cx| {
            shows(cx, format!("model-default-detail-{default}"))
                && shows(cx, "model-anthropic/claude-opus-5-5".to_owned())
        });
        let row = bounds(cx, format!("model-default-detail-{default}"));
        let opus = bounds(cx, "model-anthropic/claude-opus-5-5".to_owned());
        assert!(row.origin.y < opus.origin.y);
        until(cx, |cx| {
            shows(cx, "model-anthropic/claude-opus-5-5-check".to_owned())
        });
        until(cx, |cx| {
            shows(cx, "model-anthropic/claude-haiku-4-5".to_owned())
        });
        cx.simulate_keystrokes("escape");
        until(cx, |cx| !model_menu_open(&view, cx));
    }
}

#[gpui::test]
fn the_default_row_heads_the_first_native_source_when_only_its_provider_is_listed(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::with(|options| options.with_local_model_servers(true));
    ollama(&env);
    env.server.reply(answer("Done."));
    let (view, cx) = opened(&env, cx);
    let default = "ollama/not-listed";
    std::fs::write(
        env.settings_file(),
        json!({
            "model": default,
            "local_models": {
                "ollama_port": port(&env),
                "lm_studio_port": closed_port(),
                "probe_timeout_ms": 60_000,
            }
        })
        .to_string(),
    )
    .unwrap();
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(cx, "model-source-ollama".to_owned())
            && view.read_with(cx, |view, cx| {
                view.store()
                    .read(cx)
                    .default_model()
                    .is_some_and(|spec| spec.to_string() == default)
            })
    });
    click(cx, "model-source-anthropic");
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-opus-5-5".to_owned())
    });
    until(cx, |cx| {
        shows(cx, format!("model-default-detail-{default}"))
    });
}
