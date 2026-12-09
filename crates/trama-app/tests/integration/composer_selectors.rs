//! The selectors of the composer's footer (#183, L182 to L185) in the GPUI test context, with the
//! runtime inside the app over the fake provider.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::VisualTestContext;
use serde_json::json;
use trama_app::ThreadView;

use crate::common::{Env, Reply, answer, open_thread, shows, until};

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

#[gpui::test]
fn each_opening_of_the_selector_probes_the_local_servers_again(cx: &mut gpui::TestAppContext) {
    let env = Env::with(|options| options.with_local_model_servers(true));
    std::fs::write(
        env.settings_file(),
        json!({"local_models": {
            "ollama_port": port(&env),
            "lm_studio_port": closed_port(),
            "probe_timeout_ms": 10_000,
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
    env.server
        .always("GET", "/api/tags", Reply::text(503, "stopping"));
    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| !shows(cx, "model-source-ollama".to_owned()));
    assert!(shows(cx, "model-source-anthropic".to_owned()));
}
