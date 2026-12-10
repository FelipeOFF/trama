//! The agents the Trama knows by itself (#212, L141 to L143, L180): the Claude Agent, Codex, the
//! Gemini CLI, Antigravity, Kimi Code and Grok Build, each off until its switch `agents.<id>.enabled` turns it on,
//! with its adapter from the ACP registry. The registry and the agent are fakes on the local test
//! server: nothing goes to the network.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::agent::{FakeAgent, Script};
use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::server::{Ending, Piece};
use common::{Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use trama_core::ThreadId;
use trama_runtime::{AdapterState, AgentState, LoginState, ModelCatalog, ModelSpec, Prompt};

/// A thread with one turn on Anthropic, for the catalog of its selector.
async fn thread(env: &Env, server: &TestServer) -> ThreadId {
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("claude-opus-5-5", 32_000)]),
    );
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 5),
    ));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model(ModelSpec::new("anthropic", "claude-opus-5-5"));
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    thread
}

/// The agents the catalog lists, in its order.
fn agents(catalog: &ModelCatalog) -> Vec<&str> {
    catalog
        .sources
        .iter()
        .filter(|source| source.agent)
        .map(|source| source.id.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_known_agent_starts_off_and_its_switch_counts_at_once_without_a_declaration() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;

    let before = env.runtime.model_catalog(thread).await.unwrap();

    assert_eq!(agents(&before), Vec::<&str>::new(), "the Claude Agent too");
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {
            "kimi-code": {"enabled": true},
            "codex-acp": {"enabled": true},
            "claude-agent": {"enabled": true},
            "antigravity-acp": {"enabled": true},
            "gemini": {"enabled": true},
            "grok-build": {"enabled": true},
        }})
        .to_string(),
    )
    .unwrap();
    let on = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(
        agents(&on),
        [
            "claude-agent",
            "codex-acp",
            "gemini",
            "antigravity-acp",
            "kimi-code",
            "grok-build"
        ]
    );
    let grok = on
        .sources
        .iter()
        .find(|source| source.id == "grok-build")
        .unwrap();
    assert_eq!(grok.name, "Grok Build");
    let codex = on
        .sources
        .iter()
        .find(|source| source.id == "codex-acp")
        .unwrap();
    let models: Vec<String> = codex
        .models
        .iter()
        .map(|model| model.spec.to_string())
        .collect();
    assert_eq!(
        models,
        ["codex-acp/default"],
        "not installed yet: the agent's own model"
    );
    assert_eq!(codex.failure, None);
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"codex-acp": {"enabled": true}, "gemini": {"enabled": false}}})
            .to_string(),
    )
    .unwrap();
    let off = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(agents(&off), ["codex-acp"]);
}

fn settings(env: &Env) -> Value {
    serde_json::from_slice(&fs::read(env.runtime.instance().settings()).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_migration_turns_on_once_the_known_agents_that_already_have_threads() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    thread(&env, &server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    finish(handle).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"codex-acp": {"enabled": false}, "claude-agent": {"enabled": null}}})
            .to_string(),
    )
    .unwrap();

    env.runtime.enable_agents_with_threads().await.unwrap();

    assert_eq!(
        settings(&env)["agents"],
        json!({"codex-acp": {"enabled": false}, "claude-agent": {"enabled": true}}),
        "only the known agents with threads, and Anthropic is a provider"
    );
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"claude-agent": {"enabled": false}}}).to_string(),
    )
    .unwrap();
    env.runtime.enable_agents_with_threads().await.unwrap();
    assert_eq!(
        settings(&env)["agents"],
        json!({"claude-agent": {"enabled": false}}),
        "the migration runs once"
    );
}

/// Where the test server serves the registry and the adapters' archives.
const REGISTRY: &str = "/registry/v1/latest/registry.json";
const RELEASES: &str = "/releases/";

/// A `.tar.gz` with the executable `name`, which starts the fake agent.
fn archive(fake: &FakeAgent, name: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join(name);
    fs::write(
        &script,
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", fake.executable().display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let packed = dir.path().join("adapter.tar.gz");
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&packed)
        .arg("-C")
        .arg(dir.path())
        .arg(name)
        .status()
        .unwrap();
    assert!(status.success());
    fs::read(packed).unwrap()
}

/// Serves the registry with Codex in `version`, as a binary of this platform in `archive`.
fn serve_codex(server: &TestServer, version: &str, archive: Vec<u8>) {
    let path = format!("{RELEASES}codex-acp-{version}.tar.gz");
    let sha256 = Sha256::digest(&archive)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
    let platform = trama_acp::install::platform().unwrap();
    let registry = json!({"version": "1.0.0", "agents": [{
        "id": "codex-acp",
        "name": "Codex",
        "version": version,
        "distribution": {"binary": {platform: {
            "archive": format!("{}{path}", server.base_url()),
            "cmd": "./codex-acp",
            "sha256": sha256,
        }}},
    }]});
    server.always("GET", REGISTRY, Reply::json(200, registry));
    server.always(
        "GET",
        &path,
        Reply {
            status: 200,
            headers: Vec::new(),
            body: vec![Piece::Bytes(archive)],
            ending: Ending::Finish,
        },
    );
}

/// The runtime with the registry on the test server.
async fn env_with_registry(server: &TestServer) -> Env {
    let base = server.base_url();
    Env::with(server, move |options| {
        options.with_agent_registry(format!("{base}{REGISTRY}"), format!("{base}{RELEASES}"))
    })
    .await
}

fn state<'a>(states: &'a [AgentState], id: &str) -> &'a AgentState {
    states.iter().find(|state| state.id == id).unwrap()
}

/// The fake agent's process that only answers its login.
fn signed_in() -> Script {
    Script::handshake_with(json!({"session": {}, "auth": {"status": {}}}))
        .expect("auth/status")
        .reply(json!({"state": "authenticated"}))
}

#[tokio::test(flavor = "multi_thread")]
async fn at_startup_each_known_agent_that_is_on_gets_its_adapter_and_is_asked_its_login() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        signed_in(),
        Script::handshake_with(json!({"session": {}, "auth": {"status": {}}}))
            .expect("auth/status")
            .reply(json!({"state": "unauthenticated"})),
    ]);
    serve_codex(&server, "2.13.0", archive(&fake, "codex-acp"));
    let env = env_with_registry(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"codex-acp": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    let before = env.runtime.agent_states().unwrap();
    assert_eq!(
        before
            .iter()
            .map(|state| state.id.as_str())
            .collect::<Vec<_>>(),
        [
            "claude-agent",
            "codex-acp",
            "gemini",
            "antigravity-acp",
            "kimi-code",
            "grok-build"
        ]
    );
    assert_eq!(state(&before, "codex-acp").adapter, AdapterState::Unchecked);

    env.runtime.detect_agents().await;

    let after = env.runtime.agent_states().unwrap();
    let codex = state(&after, "codex-acp");
    assert_eq!(codex.name, "Codex");
    assert!(codex.enabled);
    assert_eq!(
        codex.adapter,
        AdapterState::Installed {
            version: Some("2.13.0".to_owned())
        }
    );
    assert_eq!(codex.login, LoginState::SignedIn);
    let gemini = state(&after, "gemini");
    assert!(!gemini.enabled);
    assert_eq!(
        (&gemini.adapter, &gemini.login),
        (&AdapterState::Unchecked, &LoginState::Unchecked),
        "an agent that is off is left alone"
    );
    assert_eq!(fake.params("auth/status").len(), 1);
    fake.gone(0).await;

    // The next opening checks the registry again, after the hour between checks.
    serve_codex(&server, "2.14.0", archive(&fake, "codex-acp"));
    fs::remove_file(env.instance().join("agents/codex-acp/update-check.json")).unwrap();
    env.runtime.detect_agents().await;

    let updated = env.runtime.agent_states().unwrap();
    let codex = state(&updated, "codex-acp");
    assert_eq!(
        codex.adapter,
        AdapterState::Installed {
            version: Some("2.14.0".to_owned())
        }
    );
    assert_eq!(codex.login, LoginState::SignedOut);
    fake.gone(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_startup_update_keeps_the_previous_adapter_and_checks_its_login() {
    let server = TestServer::start().await;
    let working = FakeAgent::new([signed_in(), signed_in()]);
    serve_codex(&server, "2.13.0", archive(&working, "codex-acp"));
    let env = env_with_registry(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"codex-acp": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    env.runtime.detect_agents().await;

    let agent_dir = env.instance().join("agents/codex-acp");
    let pointer = agent_dir.join("cached-installation");
    let previous = fs::read_to_string(&pointer).unwrap();
    let broken = FakeAgent::new([Script::default().expect("initialize").reply(json!({}))]);
    serve_codex(&server, "2.14.0", archive(&broken, "codex-acp"));
    fs::remove_file(agent_dir.join("update-check.json")).unwrap();

    env.runtime.detect_agents().await;

    assert_eq!(fs::read_to_string(pointer).unwrap(), previous);
    let states = env.runtime.agent_states().unwrap();
    let codex = state(&states, "codex-acp");
    assert!(matches!(
        &codex.adapter,
        AdapterState::Failed { installed: Some(version), .. } if version == "2.13.0"
    ));
    assert_eq!(codex.login, LoginState::SignedIn);
    assert_eq!(working.params("auth/status").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_probe_does_not_expose_the_agents_error_message() {
    let server = TestServer::start().await;
    let fake =
        FakeAgent::new([
            Script::handshake_with(json!({"session": {}, "auth": {"status": {}}}))
                .expect("auth/status")
                .fail(-32603, "fixture-private-diagnostic"),
        ]);
    serve_codex(&server, "2.13.0", archive(&fake, "codex-acp"));
    let env = env_with_registry(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"codex-acp": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    assert!(matches!(
        &state(&states, "codex-acp").login,
        LoginState::Failed { reason } if reason.contains("-32603")
            && !reason.contains("fixture-private-diagnostic")
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_registry_the_failure_goes_to_the_agent_state() {
    let server = TestServer::start().await;
    server.always("GET", REGISTRY, Reply::json(503, json!({"error": "down"})));
    let env = env_with_registry(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"kimi-code": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    let mut events = env.runtime.subscribe();

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    let kimi = state(&states, "kimi-code");
    let AdapterState::Failed { reason, installed } = &kimi.adapter else {
        panic!("not a failure: {:?}", kimi.adapter);
    };
    assert!(reason.contains("HTTP 503"), "{reason}");
    assert_eq!(installed, &None);
    assert_eq!(kimi.login, LoginState::Unchecked);
    let thread = thread(&env, &server).await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    let source = catalog
        .sources
        .iter()
        .find(|source| source.id == "kimi-code")
        .unwrap();
    assert!(source.models.is_empty());
    assert_eq!(source.failure.as_deref(), Some(reason.as_str()));
    assert_eq!(
        events.try_recv().unwrap(),
        trama_runtime::InstanceEvent::AgentsChanged
    );
}

const fn completed() -> trama_core::TurnState {
    trama_core::TurnState::Completed {
        stop: trama_core::StopReason::EndTurn,
    }
}

/// A turn on the model `spec` in a new thread of the project.
async fn turn_on(env: &Env, spec: ModelSpec) -> trama_runtime::TurnOutcome {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(spec),
        )
        .await
        .unwrap();
    finish(handle).await.1
}

/// One turn of the fake agent that says hello.
fn hello() -> Script {
    Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_agent_runs_the_turn_on_the_adapter_installed_from_the_registry() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([hello()]);
    serve_codex(&server, "2.13.0", archive(&fake, "codex-acp"));
    let env = env_with_registry(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"codex-acp": {"enabled": true}}}).to_string(),
    )
    .unwrap();

    let outcome = turn_on(&env, ModelSpec::new("codex-acp", "default")).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(fake.launched(), 1);
    let catalog = env
        .runtime
        .model_catalog(outcome.turn.thread_id)
        .await
        .unwrap();
    let codex = catalog
        .sources
        .iter()
        .find(|source| source.id == "codex-acp")
        .unwrap();
    assert_eq!(codex.models[0].spec, ModelSpec::new("codex-acp", "default"));
    assert_eq!(
        fake.launched(),
        1,
        "the selector uses the agent that is running"
    );
    let states = env.runtime.agent_states().unwrap();
    assert_eq!(
        state(&states, "codex-acp").adapter,
        AdapterState::Unchecked,
        "the turn does not report the startup check"
    );
}

/// A Node.js and an npm that install `package` with the `bin` `name` at `script`, which starts
/// the fake agent, in `bin`.
fn node_and_npm(bin: &std::path::Path, fake: &FakeAgent, package: &str, name: &str, script: &str) {
    common::xprotect::known_executable(
        &bin.join("node"),
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo v22.11.0; exit 0; fi\nexec /bin/sh \"$@\"\n",
    );
    let manifest = json!({"name": package, "bin": {name: script}});
    let launcher = format!("exec '{}' \"$@\"", fake.executable().display());
    common::xprotect::known_executable(
        &bin.join("npm"),
        &format!(
            r#"#!/bin/sh
prefix=''
while [ $# -gt 0 ]; do
  if [ "$1" = --prefix ]; then prefix="$2"; fi
  shift
done
package="$prefix/node_modules/{package}"
mkdir -p "$(dirname "$package/{script}")"
printf '%s' '{manifest}' > "$package/package.json"
printf '%s\n' '{launcher}' > "$package/{script}"
"#
        ),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gemini_cli_comes_from_npm_with_the_registry_arguments_and_the_trama_settings() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([hello()]);
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("bin");
    node_and_npm(
        &bin,
        &fake,
        "@google/gemini-cli",
        "gemini",
        "bundle/gemini.js",
    );
    server.always(
        "GET",
        REGISTRY,
        Reply::json(
            200,
            json!({"version": "1.0.0", "agents": [{
                "id": "gemini",
                "name": "Gemini CLI",
                "version": "0.72.1",
                "distribution": {"npx": {"package": "@google/gemini-cli@0.72.1", "args": ["--acp"]}},
            }]}),
        ),
    );
    let base = server.base_url();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let env = Env::with(&server, move |options| {
        options
            .with_agent_registry(format!("{base}{REGISTRY}"), format!("{base}{RELEASES}"))
            .with_agent_environment([("PATH", path.as_str()), ("HOME", "/trama-test/home")])
            .with_setting("agents.gemini.enabled", json!(true))
    })
    .await;

    let outcome = turn_on(&env, ModelSpec::new("gemini", "default")).await;

    assert_eq!(outcome.turn.state, completed());
    let launch = fake.launch(0);
    let args: Vec<&str> = launch["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(args.contains(&"--acp"), "{args:?}");
    assert!(args.contains(&"--skip-trust"), "{args:?}");
    let settings = launch["env"]["GEMINI_CLI_SYSTEM_SETTINGS_PATH"]
        .as_str()
        .unwrap();
    assert!(
        settings.starts_with(&env.instance().join("agents").display().to_string()),
        "{settings}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_claude_agent_of_the_override_is_asked_its_login_and_one_that_does_not_start_fails() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([signed_in()]);
    let env = Env::with_agent_and(&server, &fake, |options| {
        options.with_setting("agents.claude-agent.enabled", json!(true))
    })
    .await;

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    let claude = state(&states, "claude-agent");
    assert_eq!(claude.name, "Claude Agent");
    assert_eq!(claude.adapter, AdapterState::Installed { version: None });
    assert_eq!(claude.login, LoginState::SignedIn);

    fake.script([Script::default().exit(3)]);
    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    let LoginState::Failed { reason } = &state(&states, "claude-agent").login else {
        panic!("not a failure: {states:?}");
    };
    assert!(!reason.is_empty());
}

async fn turn_on_refused(env: &Env, spec: ModelSpec) -> String {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(spec),
        )
        .await
        .unwrap_err()
        .to_string()
}

/// The runtime whose agents start with a short login shell, without the person's.
async fn env_with_login_shell(server: &TestServer) -> Env {
    let base = server.base_url();
    Env::with(server, move |options| {
        options
            .with_agent_registry(format!("{base}{REGISTRY}"), format!("{base}{RELEASES}"))
            .with_agent_environment([("PATH", "/usr/bin:/bin"), ("HOME", "/trama-test/home")])
    })
    .await
}

fn write_settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

#[test]
fn a_provider_or_a_declared_agent_with_a_known_agents_id_makes_the_file_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let refused = |settings: Value| {
        fs::write(&file, settings.to_string()).unwrap();
        match trama_runtime::Settings::load([(trama_runtime::SettingsScope::Instance, &file)]) {
            Err(trama_runtime::SettingsError::Invalid { key, message, .. }) => (key, message),
            other => panic!("not refused: {other:?}"),
        }
    };

    let (key, message) = refused(json!({"providers": {"codex-acp": {
        "api": "chat_completions", "base_url": "http://localhost:1/v1",
    }}}));
    assert_eq!(key, "providers.codex-acp");
    assert!(
        message.contains("o id `codex-acp` é do agente conhecido Codex"),
        "{message}"
    );
    let (key, message) = refused(json!({"agents": {"gemini": {"command": "/bin/gemini"}}}));
    assert_eq!(key, "agents.gemini");
    assert!(
        message.contains("`gemini` é o agente conhecido Gemini CLI"),
        "{message}"
    );
    let (key, _) = refused(json!({"agents": {"kimi-code": {"enabled": true, "args": ["--x"]}}}));
    assert_eq!(key, "agents.kimi-code");
    let (key, message) = refused(json!({"providers": {"grok-build": {"preset": "xai"}}}));
    assert_eq!(key, "providers.grok-build");
    assert!(
        message.contains("o id `grok-build` é do agente conhecido Grok Build"),
        "{message}"
    );

    fs::write(
        &file,
        json!({"agents": {
            "codex": {"command": "/bin/codex"},
            "kimi-code": {"enabled": true, "args": null},
            "login_check_timeout": 5,
        }})
        .to_string(),
    )
    .unwrap();
    trama_runtime::Settings::load([(trama_runtime::SettingsScope::Instance, &file)])
        .expect("the old id is a declared agent as any other, and null clears the key");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_agent_with_more_than_its_switch_refuses_the_turn_with_the_conflict() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_setting(
            "agents.codex-acp",
            json!({"enabled": true, "args": ["--x"]}),
        )
    })
    .await;

    let refused = turn_on_refused(&env, ModelSpec::new("codex-acp", "default")).await;

    assert!(
        refused.contains("`codex-acp` é o agente conhecido Codex"),
        "{refused}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_given_with_a_known_agent_id_is_refused_with_the_conflict() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_setting(
            "providers.codex-acp",
            json!({"api": "chat_completions", "base_url": server.base_url()}),
        )
    })
    .await;

    let refused = turn_on_refused(&env, ModelSpec::new("codex-acp", "default")).await;

    assert!(
        refused.contains("`providers.codex-acp`")
            && refused.contains("o id `codex-acp` é do agente conhecido Codex"),
        "{refused}"
    );
    let check = env.runtime.check_settings(None).await.unwrap();
    assert!(
        check
            .problems
            .iter()
            .any(|problem| problem.to_string() == refused)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_is_off_refuses_the_turn_without_installing_its_adapter() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([hello()]);
    let env = env_with_login_shell(&server).await;
    write_settings(
        &env,
        &json!({"agents": {"mine": {"command": fake.executable(), "enabled": false}}}),
    );

    let codex = turn_on_refused(&env, ModelSpec::new("codex-acp", "default")).await;
    let mine = turn_on_refused(&env, ModelSpec::new("mine", "default")).await;

    assert_eq!(codex, "Turn on Codex in Settings to continue.");
    assert_eq!(mine, "Turn on mine in Settings to continue.");
    assert!(!env.instance().join("agents/codex-acp").exists());
    assert_eq!(fake.launched(), 0);
    let listed = env.runtime.instance_threads().await.unwrap();
    assert!(
        listed
            .projects
            .iter()
            .all(|project| project.threads.is_empty()),
        "no thread is born"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_whose_agent_was_turned_off_refuses_the_next_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([hello()]);
    serve_codex(&server, "2.13.0", archive(&fake, "codex-acp"));
    let env = env_with_registry(&server).await;
    write_settings(&env, &json!({"agents": {"codex-acp": {"enabled": true}}}));
    let first = turn_on(&env, ModelSpec::new("codex-acp", "default")).await;
    assert_eq!(first.turn.state, completed());

    write_settings(&env, &json!({"agents": {"codex-acp": {"enabled": false}}}));
    let refused = env
        .runtime
        .prompt_thread(first.turn.thread_id, Prompt::text("Continue"))
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, trama_runtime::RuntimeError::AgentOff { id, name }
            if id == "codex-acp" && name == "Codex"),
        "{refused:?}"
    );
    assert!(refused.is_usage());
    assert_eq!(fake.params("session/prompt").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_turn_of_an_agent_turned_off_meanwhile_fails_with_the_refusal() {
    let server = TestServer::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let go = scratch.path().join("go");
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .wait_for_file(&go)
        .chunk("sess-1", "msg-1", "First")
        .idle("sess-1", "end_turn")
        .accept_prompt()
        .chunk("sess-1", "msg-2", "Second")
        .idle("sess-1", "end_turn")]);
    let env = env_with_login_shell(&server).await;
    write_settings(
        &env,
        &json!({"agents": {"mine": {"command": fake.executable()}}}),
    );
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("mine", "default")),
        )
        .await
        .unwrap();
    fake.wait_for("session/prompt").await;

    let sent = env
        .runtime
        .prompt_thread(handle.thread(), Prompt::text("Again"))
        .await
        .unwrap();
    assert!(sent.queued().is_some(), "the prompt goes to the queue");
    write_settings(&env, &json!({"agents": {"mine": {"enabled": false}}}));
    fs::write(&go, "").unwrap();
    let (_, last) = finish(handle).await;

    let trama_core::TurnState::Failed {
        category, message, ..
    } = &last.turn.state
    else {
        panic!("the queued turn did not fail: {:?}", last.turn.state);
    };
    assert_eq!(*category, trama_core::FailureCategory::InvalidRequest);
    assert_eq!(message, "Turn on mine in Settings to continue.");
    assert_eq!(fake.params("session/prompt").len(), 1);
}

/// A fake agent's process that never answers its login, until `never` exists.
fn silent(never: &std::path::Path) -> Script {
    Script::handshake_with(json!({"session": {}, "auth": {"status": {}}}))
        .expect("auth/status")
        .wait_for_file(never)
}

#[tokio::test(flavor = "multi_thread")]
async fn at_startup_a_declared_agent_that_is_on_is_asked_its_login_without_installing_anything() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([signed_in()]);
    let env = env_with_login_shell(&server).await;
    write_settings(
        &env,
        &json!({"agents": {
            "mine": {"command": fake.executable()},
            "other": {"command": fake.executable(), "enabled": false},
        }}),
    );

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    let mine = state(&states, "mine");
    assert!(mine.enabled, "a declaration starts on");
    assert_eq!(mine.adapter, AdapterState::Declared);
    assert_eq!(mine.login, LoginState::SignedIn);
    assert_eq!(state(&states, "other").login, LoginState::Unchecked);
    assert_eq!(fake.launched(), 1);
    assert!(!env.instance().join("agents/mine").exists());
    fake.gone(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn at_startup_workspace_commands_wait_for_the_first_turn() {
    let server = TestServer::start().await;
    let instance_agent = FakeAgent::new([signed_in()]);
    let workspace_agent = FakeAgent::new([hello()]);
    let env = env_with_login_shell(&server).await;
    write_settings(
        &env,
        &json!({"agents": {
            "mine": {"command": instance_agent.executable()},
            "off": {"command": instance_agent.executable(), "enabled": false},
        }}),
    );
    env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = env.project().join(".trama/settings.json");
    fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    fs::write(
        &workspace,
        json!({"agents": {
            "mine": {"command": workspace_agent.executable()},
            "off": {"command": workspace_agent.executable(), "enabled": true},
            "local": {"command": workspace_agent.executable()},
        }})
        .to_string(),
    )
    .unwrap();

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    assert_eq!(state(&states, "mine").login, LoginState::SignedIn);
    assert_eq!(state(&states, "off").login, LoginState::Unchecked);
    assert_eq!(instance_agent.launched(), 1);
    assert_eq!(workspace_agent.launched(), 0);

    let first = turn_on(&env, ModelSpec::new("local", "default")).await;

    assert_eq!(first.turn.state, completed());
    assert_eq!(workspace_agent.launched(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_login_probe_classifies_and_sanitizes_initialization_errors() {
    let server = TestServer::start().await;
    let rejected = FakeAgent::new([Script::default()
        .expect("initialize")
        .fail(-32603, "fixture-private-diagnostic")]);
    let auth_required = FakeAgent::new([Script::default()
        .expect("initialize")
        .fail(-32000, "fixture-private-login")]);
    let env = Env::new(&server).await;
    write_settings(
        &env,
        &json!({"agents": {
            "rejected": {"command": rejected.executable()},
            "auth-required": {"command": auth_required.executable()},
        }}),
    );

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    assert_eq!(
        state(&states, "rejected").login,
        LoginState::Failed {
            reason: "O rejected recusou `initialize` (erro ACP -32603).".to_owned()
        }
    );
    assert_eq!(state(&states, "auth-required").login, LoginState::SignedOut);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_login_probe_lets_the_shell_use_its_own_timeout() {
    const CHILD: &str = "TRAMA_TEST_DECLARED_LOGIN_SHELL";
    if std::env::var_os(CHILD).is_some() {
        let scratch = tempfile::tempdir().unwrap();
        let instance = trama_runtime::Instance::at(scratch.path().join("instance"));
        let runtime = trama_runtime::Runtime::open_with(
            instance.clone(),
            trama_runtime::Options::default()
                .with_env(|_| None)
                .with_local_model_servers(false),
        )
        .await
        .unwrap();
        fs::write(
            instance.settings(),
            json!({
                "login_shell": {"timeout": 4},
                "agents": {
                    "claude-agent": {"enabled": true},
                    "mine": {"command": "/bin/false"},
                    "login_check_timeout": 1
                }
            })
            .to_string(),
        )
        .unwrap();

        runtime.detect_agents().await;

        let states = runtime.agent_states().unwrap();
        assert!(
            matches!(
                &state(&states, "mine").login,
                LoginState::Failed { reason } if reason.contains("login shell") && reason.contains("4 s")
            ),
            "{states:?}"
        );
        assert!(
            matches!(
                &state(&states, "claude-agent").adapter,
                AdapterState::Failed { reason, installed: None }
                    if reason.contains("login shell") && reason.contains("4 s")
            ),
            "{states:?}"
        );
        return;
    }

    let scratch = tempfile::tempdir().unwrap();
    let shell = scratch.path().join("shell");
    common::xprotect::known_executable(&shell, "#!/bin/sh\nexec /bin/sleep 300\n");
    let output = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "known_agents::a_declared_login_probe_lets_the_shell_use_its_own_timeout",
        ])
        .env(CHILD, "1")
        .env("SHELL", shell)
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(common::PATIENCE, output)
        .await
        .unwrap()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_agent_that_does_not_start_or_answer_in_time_fails_its_login() {
    let server = TestServer::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let fake = FakeAgent::new([Script::default()
        .expect("initialize")
        .wait_for_file(&scratch.path().join("never"))]);
    let env = env_with_login_shell(&server).await;
    write_settings(
        &env,
        &json!({"agents": {
            "late": {"command": fake.executable()},
            "missing": {"command": "no-such-agent"},
            "login_check_timeout": 5,
        }}),
    );

    tokio::join!(env.runtime.detect_agents(), fake.wait_for("initialize"));

    let states = env.runtime.agent_states().unwrap();
    assert_eq!(
        state(&states, "late").login,
        LoginState::Failed {
            reason: "O late não respondeu à consulta do login em 5 s.".to_owned()
        }
    );
    let LoginState::Failed { reason } = &state(&states, "missing").login else {
        panic!("not a failure: {states:?}");
    };
    assert!(reason.contains("`no-such-agent`"), "{reason}");
    fake.gone(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_agent_login_timeout_ends_its_process_and_the_next_detection_retries() {
    let server = TestServer::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let fake = FakeAgent::new([silent(&scratch.path().join("never")), signed_in()]);
    let env = Env::with_agent_and(&server, &fake, |options| options).await;
    write_settings(
        &env,
        &json!({"agents": {"claude-agent": {"enabled": true}, "login_check_timeout": 5}}),
    );

    tokio::join!(env.runtime.detect_agents(), fake.wait_for("auth/status"));

    let states = env.runtime.agent_states().unwrap();
    assert_eq!(
        state(&states, "claude-agent").login,
        LoginState::Failed {
            reason: "O Claude Agent não respondeu à consulta do login em 5 s.".to_owned()
        }
    );
    fake.gone(0).await;

    write_settings(
        &env,
        &json!({"agents": {"claude-agent": {"enabled": true}}}),
    );
    env.runtime.detect_agents().await;
    let states = env.runtime.agent_states().unwrap();
    assert_eq!(state(&states, "claude-agent").login, LoginState::SignedIn);
    assert_eq!(fake.params("auth/status").len(), 2);
    fake.gone(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_that_does_not_start_in_time_goes_back_to_the_previous_adapter() {
    let server = TestServer::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let working = FakeAgent::new([signed_in()]);
    serve_codex(&server, "2.13.0", archive(&working, "codex-acp"));
    let env = env_with_registry(&server).await;
    write_settings(&env, &json!({"agents": {"codex-acp": {"enabled": true}}}));
    env.runtime.detect_agents().await;
    let agent_dir = env.instance().join("agents/codex-acp");
    let pointer = agent_dir.join("cached-installation");
    let previous = fs::read_to_string(&pointer).unwrap();
    let late = FakeAgent::new([Script::default()
        .expect("initialize")
        .wait_for_file(&scratch.path().join("never"))]);
    serve_codex(&server, "2.14.0", archive(&late, "codex-acp"));
    fs::remove_file(agent_dir.join("update-check.json")).unwrap();

    write_settings(
        &env,
        &json!({"agents": {"codex-acp": {"enabled": true}, "login_check_timeout": 5}}),
    );
    tokio::join!(env.runtime.detect_agents(), late.wait_for("initialize"));

    assert_eq!(fs::read_to_string(pointer).unwrap(), previous);
    let states = env.runtime.agent_states().unwrap();
    let codex = state(&states, "codex-acp");
    assert!(matches!(
        &codex.adapter,
        AdapterState::Failed { installed: Some(version), .. } if version == "2.13.0"
    ));
    assert_eq!(
        codex.login,
        LoginState::Failed {
            reason: "O Codex não respondeu à consulta do login em 5 s.".to_owned()
        }
    );
    late.gone(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn at_startup_an_agent_on_only_in_a_workspace_of_the_instance_is_detected() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([signed_in()]);
    serve_codex(&server, "2.13.0", archive(&fake, "codex-acp"));
    let env = env_with_registry(&server).await;
    env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = env.project().join(".trama/settings.json");
    fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    fs::write(
        &workspace,
        json!({"agents": {"codex-acp": {"enabled": true}}}).to_string(),
    )
    .unwrap();

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    let codex = state(&states, "codex-acp");
    assert!(!codex.enabled, "the instance's switch is still off");
    assert_eq!(
        codex.adapter,
        AdapterState::Installed {
            version: Some("2.13.0".to_owned())
        }
    );
    assert_eq!(codex.login, LoginState::SignedIn);
}

/// Serves the registry with Grok Build as its entry lists it: `npx` with the `agent stdio`
/// arguments (L180).
fn serve_grok_build(server: &TestServer) {
    server.always(
        "GET",
        REGISTRY,
        Reply::json(
            200,
            json!({"version": "1.0.0", "agents": [{
                "id": "grok-build",
                "name": "Grok Build",
                "version": "1.0.108",
                "distribution": {"npx": {
                    "package": "@xai-official/grok@1.0.108",
                    "args": ["agent", "stdio"],
                }},
            }]}),
        ),
    );
}

/// The runtime with Grok Build on the registry of the test server and a Node.js and an npm that
/// install it as the fake agent, with `setting` applied.
async fn env_with_grok_build(
    server: &TestServer,
    fake: &FakeAgent,
    tools: &std::path::Path,
    setting: Option<(&'static str, Value)>,
) -> Env {
    let bin = tools.join("bin");
    node_and_npm(&bin, fake, "@xai-official/grok", "grok", "bin/grok");
    serve_grok_build(server);
    let base = server.base_url();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    Env::with(server, move |options| {
        let options = options
            .with_agent_registry(format!("{base}{REGISTRY}"), format!("{base}{RELEASES}"))
            .with_agent_environment([("PATH", path.as_str()), ("HOME", "/trama-test/home")]);
        match setting {
            Some((key, value)) => options.with_setting(key, value),
            None => options,
        }
    })
    .await
}

/// The arguments the fake agent's process `index` started with.
fn launch_args(fake: &FakeAgent, index: usize) -> Vec<String> {
    fake.launch(index)["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn at_startup_grok_build_comes_from_npm_with_the_registry_arguments_and_its_own_login() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([signed_in()]);
    let tools = tempfile::tempdir().unwrap();
    let env = env_with_grok_build(&server, &fake, tools.path(), None).await;
    write_settings(&env, &json!({"agents": {"grok-build": {"enabled": true}}}));

    env.runtime.detect_agents().await;

    let states = env.runtime.agent_states().unwrap();
    let grok = state(&states, "grok-build");
    assert_eq!(grok.name, "Grok Build");
    assert!(grok.enabled);
    assert_eq!(
        grok.adapter,
        AdapterState::Installed {
            version: Some("1.0.108".to_owned())
        }
    );
    assert_eq!(grok.login, LoginState::SignedIn);
    let args = launch_args(&fake, 0);
    assert!(
        args.windows(2).any(|pair| pair == ["agent", "stdio"]),
        "{args:?}"
    );
    assert!(
        env.instance().join("agents").join("grok-build").exists(),
        "the adapter goes to the folder of its registry id"
    );
    fake.gone(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn grok_build_runs_the_turn_and_is_turned_on_even_after_the_first_migration_ran() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([hello()]);
    let tools = tempfile::tempdir().unwrap();
    let env = env_with_grok_build(
        &server,
        &fake,
        tools.path(),
        Some(("agents.grok-build.enabled", json!(true))),
    )
    .await;
    // A database where the first migration of the switches already ran, before Grok Build.
    trama_db::Db::open(&env.runtime.instance().database(), env.clock.clone())
        .unwrap()
        .finish_settings_migration(trama_db::ENABLE_AGENTS_WITH_THREADS)
        .unwrap();

    let outcome = turn_on(&env, ModelSpec::new("grok-build", "default")).await;

    assert_eq!(outcome.turn.state, completed());
    env.runtime.enable_agents_with_threads().await.unwrap();
    assert_eq!(
        settings(&env)["agents"],
        json!({"grok-build": {"enabled": true}})
    );
    write_settings(&env, &json!({"agents": {"grok-build": {"enabled": false}}}));
    env.runtime.enable_agents_with_threads().await.unwrap();
    assert_eq!(
        settings(&env)["agents"],
        json!({"grok-build": {"enabled": false}}),
        "it runs once"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn refreshing_one_agent_asks_its_login_and_tells_its_state() {
    let server = TestServer::start().await;
    let signed_out = Script::handshake_with(json!({"session": {}, "auth": {"status": {}}}))
        .expect("auth/status")
        .reply(json!({"state": "unauthenticated"}));
    let fake = FakeAgent::new([signed_out, signed_in()]);
    let env = Env::with_agent_switch_in_files(&server, &fake).await;

    let off = env.runtime.refresh_agent("claude-agent").await.unwrap();
    assert!(!off.enabled);
    assert_eq!(
        off.login,
        LoginState::Unchecked,
        "an agent that is off is not asked"
    );

    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"claude-agent": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    let first = env.runtime.refresh_agent("claude-agent").await.unwrap();
    assert_eq!(first.login, LoginState::SignedOut);
    let second = env.runtime.refresh_agent("claude-agent").await.unwrap();
    assert_eq!(second.login, LoginState::SignedIn);
    assert_eq!(
        state(&env.runtime.agent_states().unwrap(), "claude-agent").login,
        LoginState::SignedIn
    );
    assert!(env.runtime.refresh_agent("not-an-agent").await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_refreshes_share_a_single_agent_probe() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([signed_in()]);
    let env = Env::with_agent_switch_in_files(&server, &fake).await;
    write_settings(
        &env,
        &json!({"agents": {"claude-agent": {"enabled": true}}}),
    );

    let (first, second) = tokio::join!(
        env.runtime.refresh_agent("claude-agent"),
        env.runtime.refresh_agent("claude-agent"),
    );

    assert_eq!(first.unwrap().login, LoginState::SignedIn);
    assert_eq!(second.unwrap().login, LoginState::SignedIn);
    assert_eq!(fake.launched(), 1);
}
