//! A tool `trama_settings` pela API do runtime (H45): o modelo roteirizado pede a tool num turno, e
//! o teste lê o resultado que o request seguinte leva de volta a ele e os arquivos de settings.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::agent::{FakeAgent, Script};
use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, TurnState};
use trama_runtime::{ModelSpec, Options, Prompt, SANDBOX_SETTING, SETTINGS_SCHEMA};

/// Um projeto aberto como workspace e um modelo roteirizado que chama a tool uma vez por turno.
struct Project {
    server: TestServer,
    env: Env,
}

/// O resultado que o modelo recebe de uma chamada.
#[derive(Debug)]
struct Answer {
    content: String,
    is_error: bool,
}

impl Answer {
    /// O resultado de uma chamada que deu certo, lido como JSON.
    fn json(&self) -> Value {
        assert!(!self.is_error, "a chamada falhou: {self:?}");
        serde_json::from_str(&self.content).unwrap()
    }

    fn assert_ok_mentions(&self, expected: &str) {
        assert!(!self.is_error, "a chamada falhou: {self:?}");
        assert!(self.content.contains(expected), "{self:?}");
    }

    fn assert_error_mentions(&self, expected: &str) {
        assert!(self.is_error, "a chamada não falhou: {self:?}");
        assert!(self.content.contains(expected), "{self:?}");
    }
}

impl Project {
    async fn new() -> Self {
        Self::with(|options| options).await
    }

    async fn with(adjust: impl FnOnce(Options) -> Options) -> Self {
        let server = TestServer::start().await;
        let env = Env::with(&server, adjust).await;
        env.runtime.open_workspace(env.project()).await.unwrap();
        Self { server, env }
    }

    fn instance_file(&self) -> PathBuf {
        self.env.runtime.instance().settings()
    }

    /// O arquivo do workspace, no caminho que o runtime guarda, canonicalizado.
    fn workspace_file(&self) -> PathBuf {
        fs::canonicalize(self.env.project())
            .unwrap()
            .join(".trama")
            .join("settings.json")
    }

    fn write(file: &Path, settings: &Value) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, settings.to_string()).unwrap();
    }

    /// As settings do arquivo, ou `None` quando ele não existe.
    fn read(file: &Path) -> Option<Value> {
        fs::read_to_string(file)
            .ok()
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    /// Roda um turno em que o modelo chama a tool com `input`, e devolve o resultado.
    async fn call(&self, input: Value) -> Answer {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", "trama_settings", &input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (_, outcome) = finish(self.env.start("Mude a setting").await).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        let request = self.server.requests().last().unwrap().json();
        let messages = common::messages(&request);
        let result = &messages[2]["content"][0];
        assert_eq!(result["tool_use_id"], "toolu_1");
        Answer {
            content: result["content"].as_str().unwrap().to_owned(),
            is_error: result["is_error"].as_bool().unwrap(),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn schema_gives_the_whole_published_schema_the_documentation_and_the_settings_files() {
    let project = Project::new().await;

    let answer = project.call(json!({ "op": "schema" })).await;

    // O schema e a documentação passam de uma página, e mesmo assim vão inteiros, sem handle.
    let published: Value = serde_json::from_str(SETTINGS_SCHEMA).unwrap();
    assert!(answer.content.len() > 16 * 1024, "{}", answer.content.len());
    answer.assert_ok_mentions(&published.to_string());
    assert!(!answer.content.contains("retained as"), "{answer:?}");
    answer.assert_ok_mentions("Os segredos nunca entram nas settings");
    answer.assert_ok_mentions(&format!("instance: {}", project.instance_file().display()));
    answer.assert_ok_mentions(&format!(
        "workspace: {}",
        project.workspace_file().display()
    ));
    assert!(!answer.content.contains("<!-- chaves"), "{answer:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn get_gives_the_effective_value_and_the_file_the_flag_or_the_default_it_comes_from() {
    let project = Project::with(|options| options.with_setting(SANDBOX_SETTING, true)).await;
    let (instance, workspace) = (project.instance_file(), project.workspace_file());
    Project::write(
        &instance,
        &json!({ "auto_resume": false, "compaction": { "method": "jev" } }),
    );
    Project::write(
        &workspace,
        &json!({ "compaction": { "method": "reference" }, "sandbox": { "enabled": false } }),
    );

    let auto_resume = project
        .call(json!({ "op": "get", "path": "/auto_resume" }))
        .await;
    let method = project
        .call(json!({ "op": "get", "path": "/compaction/method" }))
        .await;
    let sandbox = project
        .call(json!({ "op": "get", "path": "/sandbox/enabled" }))
        .await;
    let timeout = project
        .call(json!({ "op": "get", "path": "/terminal/max_timeout_ms" }))
        .await;
    let model = project.call(json!({ "op": "get", "path": "/model" })).await;
    let everything = project.call(json!({ "op": "get" })).await;

    assert_eq!(
        auto_resume.json(),
        json!({ "path": "/auto_resume", "value": false, "source": "instance", "file": instance })
    );
    assert_eq!(
        method.json(),
        json!({
            "path": "/compaction/method",
            "value": "reference",
            "source": "workspace",
            "file": workspace,
        })
    );
    assert_eq!(
        sandbox.json(),
        json!({ "path": "/sandbox/enabled", "value": true, "source": "cli_flag", "file": null })
    );
    assert_eq!(
        timeout.json(),
        json!({ "path": "/terminal/max_timeout_ms", "source": "default", "default": 0 })
    );
    assert_eq!(model.json()["source"], "default");
    assert!(
        model.json()["default"]
            .as_str()
            .unwrap()
            .contains("anthropic/claude-opus-5-5"),
        "{model:?}"
    );
    assert_eq!(
        everything.json()["value"],
        json!({
            "auto_resume": false,
            "compaction": { "method": "reference" },
            "sandbox": { "enabled": true },
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn get_with_a_scope_gives_the_value_of_that_file_alone() {
    let project = Project::new().await;
    let (instance, workspace) = (project.instance_file(), project.workspace_file());
    Project::write(
        &instance,
        &json!({ "agents": { "agy": { "command": "agy", "args": ["acp"] } } }),
    );
    Project::write(&workspace, &json!({ "sandbox": null }));

    let command = project
        .call(json!({ "op": "get", "path": "/agents/agy/command", "scope": "instance" }))
        .await;
    let nulled = project
        .call(json!({ "op": "get", "path": "/sandbox", "scope": "workspace" }))
        .await;
    let missing = project
        .call(json!({ "op": "get", "path": "/agents", "scope": "workspace" }))
        .await;
    let whole = project
        .call(json!({ "op": "get", "path": "", "scope": "workspace" }))
        .await;
    let unknown = project
        .call(json!({ "op": "get", "path": "/sandbox/paths" }))
        .await;
    let malformed = project
        .call(json!({ "op": "get", "path": "sandbox" }))
        .await;

    assert_eq!(
        command.json(),
        json!({
            "path": "/agents/agy/command",
            "scope": "instance",
            "file": instance,
            "set": true,
            "value": "agy",
        })
    );
    assert_eq!(nulled.json()["set"], true);
    assert_eq!(nulled.json()["value"], Value::Null);
    assert_eq!(missing.json()["set"], false);
    assert_eq!(whole.json()["value"], json!({ "sandbox": null }));
    unknown.assert_error_mentions("does not describe `/sandbox/paths`");
    malformed.assert_error_mentions("JSON Pointer");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_writes_the_value_in_the_file_of_the_scope_and_says_it_holds_from_the_next_turn() {
    let project = Project::new().await;
    let (instance, workspace) = (project.instance_file(), project.workspace_file());
    Project::write(&instance, &json!({ "auto_resume": false }));

    let sandbox = project
        .call(json!({
            "op": "set", "path": "/sandbox/enabled", "value": true, "scope": "workspace",
        }))
        .await;
    let jev = project
        .call(json!({
            "op": "set", "path": "/compaction/jev/model", "value": "jev-2", "scope": "instance",
        }))
        .await;
    let effective = project
        .call(json!({ "op": "get", "path": "/sandbox/enabled" }))
        .await;

    sandbox.assert_ok_mentions(&workspace.display().to_string());
    sandbox.assert_ok_mentions("next round");
    jev.assert_ok_mentions(&instance.display().to_string());
    assert_eq!(
        Project::read(&workspace),
        Some(json!({ "sandbox": { "enabled": true } }))
    );
    assert_eq!(
        Project::read(&instance),
        Some(json!({ "auto_resume": false, "compaction": { "jev": { "model": "jev-2" } } }))
    );
    assert_eq!(effective.json()["source"], "workspace");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_refuses_without_writing_a_change_the_schema_or_a_turn_would_not_accept() {
    let project = Project::new().await;
    let (instance, workspace) = (project.instance_file(), project.workspace_file());
    let before = json!({ "auto_resume": false });
    Project::write(&instance, &before);

    for (input, reason) in [
        (
            json!({ "op": "set", "path": "/auto_resume", "value": "sim", "scope": "instance" }),
            "true ou false",
        ),
        (
            json!({ "op": "set", "path": "/sandbox/paths", "value": ["/tmp"], "scope": "workspace" }),
            "a chave `paths` não existe",
        ),
        (
            json!({ "op": "set", "path": "/model", "value": "nao-existe/x", "scope": "workspace" }),
            "`nao-existe`",
        ),
        (
            json!({
                "op": "set", "path": "/providers/anthropic/preset", "value": "ollama",
                "scope": "instance",
            }),
            "provider custom",
        ),
        (
            json!({
                "op": "set", "path": "/providers/meu", "value": { "base_url": "http://x" },
                "scope": "instance",
            }),
            "`preset`",
        ),
        (
            json!({ "op": "set", "path": "", "value": {}, "scope": "instance" }),
            "below the root",
        ),
        (
            json!({ "op": "set", "path": "/auto_resume", "scope": "instance" }),
            "needs a `value`",
        ),
        (
            json!({ "op": "set", "path": "/auto_resume", "value": true }),
            "`scope`",
        ),
        (
            json!({ "op": "get", "path": "/auto_resume", "value": true }),
            "Only `set`",
        ),
        (
            json!({ "op": "set", "path": "/auto_resume/x", "value": true, "scope": "instance" }),
            "neither an object nor a list",
        ),
        (json!({ "op": "trocar" }), "Invalid input"),
    ] {
        let answer = project.call(input.clone()).await;

        answer.assert_error_mentions(reason);
        assert_eq!(Project::read(&instance), Some(before.clone()), "{input}");
        assert_eq!(Project::read(&workspace), None, "{input}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unset_removes_the_key_from_the_file_of_the_scope_and_the_other_file_shows_through() {
    let project = Project::new().await;
    let (instance, workspace) = (project.instance_file(), project.workspace_file());
    Project::write(
        &instance,
        &json!({ "auto_resume": false, "sandbox": { "enabled": true } }),
    );
    Project::write(&workspace, &json!({ "auto_resume": true }));

    let removed = project
        .call(json!({ "op": "unset", "path": "/auto_resume", "scope": "workspace" }))
        .await;
    let effective = project
        .call(json!({ "op": "get", "path": "/auto_resume" }))
        .await;
    let nested = project
        .call(json!({ "op": "unset", "path": "/sandbox/enabled", "scope": "instance" }))
        .await;
    let missing = project
        .call(json!({ "op": "unset", "path": "/model", "scope": "instance" }))
        .await;

    removed.assert_ok_mentions("Removed `/auto_resume`");
    removed.assert_ok_mentions("next round");
    assert_eq!(Project::read(&workspace), Some(json!({})));
    assert_eq!(effective.json()["source"], "instance");
    assert_eq!(effective.json()["value"], false);
    nested.assert_ok_mentions(&instance.display().to_string());
    assert_eq!(
        Project::read(&instance),
        Some(json!({ "auto_resume": false, "sandbox": {} }))
    );
    missing.assert_error_mentions("`/model` is not set");
}

#[tokio::test(flavor = "multi_thread")]
async fn get_redacts_provider_headers_and_agent_environment_and_set_keeps_them_one_by_one() {
    let project = Project::new().await;
    let instance = project.instance_file();
    let gateway = json!({
        "api": "chat_completions",
        "base_url": "http://localhost:1",
        "headers": { "Authorization": "Bearer segredo", "x-equipe": "trama" },
    });
    Project::write(
        &instance,
        &json!({
            "providers": { "gateway": gateway },
            "agents": { "agy": { "command": "agy", "env": { "AGY_TOKEN": "outro-segredo" } } },
        }),
    );

    let everything = project.call(json!({ "op": "get" })).await;
    let header = project
        .call(json!({ "op": "get", "path": "/providers/gateway/headers/Authorization" }))
        .await;
    let agent = project
        .call(json!({ "op": "get", "path": "/agents/agy", "scope": "instance" }))
        .await;
    let shown = project
        .call(json!({ "op": "get", "path": "/providers/gateway" }))
        .await;
    let placeholder = project
        .call(json!({
            "op": "set", "path": "/providers/gateway", "value": shown.json()["value"],
            "scope": "instance",
        }))
        .await;
    let replaced = project
        .call(json!({
            "op": "set", "path": "/providers/gateway/headers/Authorization",
            "value": "Bearer novo", "scope": "instance",
        }))
        .await;

    for answer in [&everything, &header, &agent, &shown, &replaced] {
        assert!(!answer.content.contains("segredo"), "{answer:?}");
        assert!(!answer.content.contains("Bearer"), "{answer:?}");
    }
    assert_eq!(
        everything.json()["value"]["providers"]["gateway"]["headers"],
        json!({ "Authorization": "[redacted]", "x-equipe": "[redacted]" })
    );
    assert_eq!(header.json()["value"], "[redacted]");
    assert_eq!(
        agent.json()["value"],
        json!({ "command": "agy", "env": { "AGY_TOKEN": "[redacted]" } })
    );
    placeholder.assert_error_mentions("`/providers/gateway/headers/Authorization`");
    replaced.assert_ok_mentions("[redacted]");
    let written = Project::read(&instance).unwrap();
    assert_eq!(
        written["providers"]["gateway"]["headers"],
        json!({ "Authorization": "Bearer novo", "x-equipe": "trama" })
    );
    assert_eq!(
        written["agents"]["agy"]["env"]["AGY_TOKEN"],
        "outro-segredo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn get_redacts_each_agent_argument_and_keeps_how_many_there_are() {
    let project = Project::new().await;
    Project::write(
        &project.instance_file(),
        &json!({ "agents": { "agy": { "command": "agy", "args": ["acp", "--token=segredo"] } } }),
    );

    let list = project
        .call(json!({ "op": "get", "path": "/agents/agy/args" }))
        .await;
    let item = project
        .call(json!({ "op": "get", "path": "/agents/agy/args/1", "scope": "instance" }))
        .await;

    for answer in [&list, &item] {
        assert!(!answer.content.contains("segredo"), "{answer:?}");
    }
    assert_eq!(list.json()["value"], json!(["[redacted]", "[redacted]"]));
    assert_eq!(item.json()["value"], "[redacted]");
}

#[tokio::test(flavor = "multi_thread")]
async fn get_of_an_ancestor_redacts_the_agent_arguments_inside_it() {
    let project = Project::new().await;
    let (instance, workspace) = (project.instance_file(), project.workspace_file());
    Project::write(
        &instance,
        &json!({ "agents": { "agy": { "command": "agy", "args": ["--token=segredo"] } } }),
    );
    Project::write(
        &workspace,
        &json!({ "agents": { "outro": { "command": "outro", "args": ["acp", "--key=segredo"] } } }),
    );

    let agent = project
        .call(json!({ "op": "get", "path": "/agents/agy" }))
        .await;
    let agents = project
        .call(json!({ "op": "get", "path": "/agents", "scope": "workspace" }))
        .await;
    let everything = project.call(json!({ "op": "get" })).await;

    for answer in [&agent, &agents, &everything] {
        assert!(!answer.content.contains("segredo"), "{answer:?}");
    }
    assert_eq!(
        agent.json()["value"],
        json!({ "command": "agy", "args": ["[redacted]"] })
    );
    assert_eq!(
        agents.json()["value"],
        json!({ "outro": { "command": "outro", "args": ["[redacted]", "[redacted]"] } })
    );
    assert_eq!(
        everything.json()["value"]["agents"],
        json!({
            "agy": { "command": "agy", "args": ["[redacted]"] },
            "outro": { "command": "outro", "args": ["[redacted]", "[redacted]"] },
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn get_redacts_only_the_user_and_password_of_a_url_and_keeps_a_url_without_them() {
    let project = Project::new().await;
    let gateway = "https://ana:segredo@llm.example.com:8443/v1?x=1#y";
    let local = "http://localhost:1/v1?owner=ana@example.com";
    Project::write(
        &project.instance_file(),
        &json!({
            "providers": {
                "gateway": { "api": "chat_completions", "base_url": gateway },
                "local": { "api": "chat_completions", "base_url": local },
            },
            "compaction": { "jev": { "url": "https://segredo@jev.example.com/@v1" } },
        }),
    );

    let with_userinfo = project
        .call(json!({ "op": "get", "path": "/providers/gateway/base_url" }))
        .await;
    let without_userinfo = project
        .call(json!({ "op": "get", "path": "/providers/local/base_url" }))
        .await;
    let everything = project.call(json!({ "op": "get" })).await;

    for answer in [&with_userinfo, &everything] {
        assert!(!answer.content.contains("segredo"), "{answer:?}");
    }
    assert_eq!(
        with_userinfo.json()["value"],
        "https://[redacted]@llm.example.com:8443/v1?x=1#y"
    );
    assert_eq!(without_userinfo.json()["value"], local);
    let value = &everything.json()["value"];
    assert_eq!(
        value["compaction"]["jev"]["url"],
        "https://[redacted]@jev.example.com/@v1"
    );
    assert_eq!(value["providers"]["local"]["base_url"], local);
}

#[tokio::test(flavor = "multi_thread")]
async fn get_redacts_every_url_with_a_user_and_password_in_the_same_value() {
    let project = Project::new().await;
    let both =
        "https://ana:segredo@um.example.com/v1 https://bia:outro-segredo@dois.example.com/v2";
    let prefixed = "backup=https://cia:terceiro-segredo@tres.example.com/v3";
    Project::write(
        &project.instance_file(),
        &json!({
            "providers": {
                "gateway": { "api": "chat_completions", "base_url": both },
                "local": { "api": "chat_completions", "base_url": prefixed },
            },
        }),
    );

    let two = project
        .call(json!({ "op": "get", "path": "/providers/gateway/base_url" }))
        .await;
    let inside = project
        .call(json!({ "op": "get", "path": "/providers/local/base_url" }))
        .await;

    for answer in [&two, &inside] {
        assert!(!answer.content.contains("segredo"), "{answer:?}");
    }
    assert_eq!(
        two.json()["value"],
        "https://[redacted]@um.example.com/v1 https://[redacted]@dois.example.com/v2"
    );
    assert_eq!(
        inside.json()["value"],
        "backup=https://[redacted]@tres.example.com/v3"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn set_refuses_the_placeholder_in_any_url_of_the_value_without_writing() {
    let project = Project::new().await;
    let instance = project.instance_file();
    let before = json!({
        "providers": {
            "gateway": {
                "api": "chat_completions",
                "base_url": "https://ana:segredo@um.example.com/v1 https://bia:outro@dois.example.com/v2",
            },
        },
    });
    Project::write(&instance, &before);

    for value in [
        json!("https://[redacted]@um.example.com/v1 https://[redacted]@dois.example.com/v2"),
        json!("https://ana:novo@um.example.com/v1 https://[redacted]@dois.example.com/v2"),
    ] {
        let answer = project
            .call(json!({
                "op": "set", "path": "/providers/gateway/base_url", "value": value,
                "scope": "instance",
            }))
            .await;

        answer.assert_error_mentions(
            "`/providers/gateway/base_url` holds the `[redacted]` placeholder",
        );
        assert_eq!(Project::read(&instance), Some(before.clone()), "{value}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn set_refuses_the_placeholder_in_an_agent_argument_and_in_a_url_without_writing() {
    let project = Project::new().await;
    let instance = project.instance_file();
    let before = json!({
        "agents": { "agy": { "command": "agy", "args": ["--token=segredo"] } },
        "providers": {
            "gateway": { "api": "chat_completions", "base_url": "https://ana:segredo@llm.example.com/v1" },
        },
    });
    Project::write(&instance, &before);
    let agent = project
        .call(json!({ "op": "get", "path": "/agents/agy" }))
        .await;
    let gateway = project
        .call(json!({ "op": "get", "path": "/providers/gateway" }))
        .await;

    for (path, value, at) in [
        (
            "/agents/agy",
            agent.json()["value"].clone(),
            "/agents/agy/args/0",
        ),
        (
            "/agents/agy/args",
            json!(["acp", "[redacted]"]),
            "/agents/agy/args/1",
        ),
        (
            "/agents/agy/args/-",
            json!("[redacted]"),
            "/agents/agy/args/-",
        ),
        (
            "/providers/gateway",
            gateway.json()["value"].clone(),
            "/providers/gateway/base_url",
        ),
        (
            "/providers/gateway/base_url",
            json!("https://[redacted]@outro.example.com/v1"),
            "/providers/gateway/base_url",
        ),
    ] {
        let answer = project
            .call(json!({ "op": "set", "path": path, "value": value, "scope": "instance" }))
            .await;

        answer.assert_error_mentions(&format!("`{at}` holds the `[redacted]` placeholder"));
        assert_eq!(Project::read(&instance), Some(before.clone()), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn set_writes_a_url_with_its_user_and_password_and_says_so_without_them() {
    let project = Project::new().await;
    let instance = project.instance_file();
    Project::write(
        &instance,
        &json!({ "providers": { "gateway": { "api": "chat_completions", "base_url": "http://x" } } }),
    );

    let answer = project
        .call(json!({
            "op": "set", "path": "/providers/gateway/base_url",
            "value": "https://ana:novo-segredo@llm.example.com/v1", "scope": "instance",
        }))
        .await;

    answer.assert_ok_mentions("\"https://[redacted]@llm.example.com/v1\"");
    assert!(!answer.content.contains("segredo"), "{answer:?}");
    assert_eq!(
        Project::read(&instance).unwrap()["providers"]["gateway"]["base_url"],
        "https://ana:novo-segredo@llm.example.com/v1"
    );
}

/// A descrição do `terminal` em cada request de turno que o servidor recebeu, em ordem.
fn terminal_descriptions(server: &TestServer) -> Vec<String> {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/messages")
        .filter_map(|request| {
            let body = request.json();
            let tools = body["tools"].as_array()?.clone();
            tools
                .iter()
                .find(|tool| tool["name"] == "terminal")
                .map(|tool| tool["description"].as_str().unwrap().to_owned())
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setting_changed_by_the_tool_holds_from_the_next_round_on() {
    let project = Project::new().await;

    project
        .call(json!({
            "op": "set", "path": "/sandbox/enabled", "value": true, "scope": "instance",
        }))
        .await
        .assert_ok_mentions("next round");
    project.server.reply(Reply::sse(
        message_start("msg_3", 10) + &text_block(0, &["Ok."]) + &message_end("end_turn", 1),
    ));
    finish(project.env.start("Oi").await).await;

    let descriptions = terminal_descriptions(&project.server);
    assert_eq!(descriptions.len(), 3, "{descriptions:?}");
    assert!(
        !descriptions[0].contains("## Sandbox"),
        "{}",
        descriptions[0]
    );
    assert_eq!(descriptions[1], descriptions[2]);
    assert!(
        descriptions[1].contains("## Sandbox"),
        "{}",
        descriptions[1]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_agent_turn_gets_no_settings_tool_and_edits_the_files_with_its_own_tools() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")]);
    let command = fake.executable().display().to_string();
    let env = Env::with(&server, move |options| {
        options.with_setting("agents.agy", json!({ "command": command, "args": ["acp"] }))
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let prompt = Prompt::text("Ligue o sandbox").with_model(ModelSpec::new("agy", "default"));
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(
        fake.params("session/new"),
        [json!({ "cwd": env.project().canonicalize().unwrap() })]
    );
    let received = serde_json::to_string(&fake.received()).unwrap();
    assert!(!received.contains("trama_settings"), "{received}");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.path != "/v1/messages")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn get_redacts_the_headers_of_the_mcp_servers_and_set_refuses_the_placeholder() {
    let project = Project::new().await;
    let workspace = project.workspace_file();
    Project::write(
        &workspace,
        &json!({ "mcp": { "servers": { "remoto": {
            "url": "https://mcp.example/mcp",
            "headers": { "Authorization": "Bearer segredo-do-mcp", "X-Conta": "${CONTA}" },
        } } } }),
    );

    let everything = project.call(json!({ "op": "get" })).await;
    let server = project
        .call(json!({ "op": "get", "path": "/mcp/servers/remoto", "scope": "workspace" }))
        .await;
    let header = project
        .call(json!({ "op": "get", "path": "/mcp/servers/remoto/headers/Authorization" }))
        .await;
    let placeholder = project
        .call(json!({
            "op": "set", "path": "/mcp/servers/remoto", "value": server.json()["value"],
            "scope": "workspace",
        }))
        .await;

    for answer in [&everything, &server, &header] {
        assert!(!answer.content.contains("segredo-do-mcp"), "{answer:?}");
    }
    assert_eq!(
        server.json()["value"],
        json!({
            "url": "https://mcp.example/mcp",
            "headers": { "Authorization": "[redacted]", "X-Conta": "[redacted]" },
        })
    );
    assert_eq!(
        everything.json()["value"]["mcp"]["servers"]["remoto"]["headers"],
        json!({ "Authorization": "[redacted]", "X-Conta": "[redacted]" })
    );
    assert_eq!(header.json()["value"], "[redacted]");
    placeholder.assert_error_mentions("`/mcp/servers/remoto/headers/Authorization`");
    assert_eq!(
        Project::read(&workspace).unwrap()["mcp"]["servers"]["remoto"]["headers"],
        json!({ "Authorization": "Bearer segredo-do-mcp", "X-Conta": "${CONTA}" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn get_redacts_the_environment_and_the_arguments_of_a_stdio_mcp_server_as_in_the_agents() {
    let project = Project::new().await;
    let workspace = project.workspace_file();
    Project::write(
        &workspace,
        &json!({ "mcp": { "servers": { "local": {
            "command": "mcp-local",
            "args": ["--token", "segredo-do-arg"],
            "env": { "API_TOKEN": "segredo-do-env" },
        } } } }),
    );

    let everything = project.call(json!({ "op": "get" })).await;
    let server = project
        .call(json!({ "op": "get", "path": "/mcp/servers/local", "scope": "workspace" }))
        .await;
    let argument = project
        .call(json!({ "op": "get", "path": "/mcp/servers/local/args/1" }))
        .await;
    let placeholder = project
        .call(json!({
            "op": "set", "path": "/mcp/servers/local", "value": server.json()["value"],
            "scope": "workspace",
        }))
        .await;

    for answer in [&everything, &server, &argument] {
        assert!(!answer.content.contains("segredo-do"), "{answer:?}");
    }
    assert_eq!(
        server.json()["value"],
        json!({
            "command": "mcp-local",
            "args": ["[redacted]", "[redacted]"],
            "env": { "API_TOKEN": "[redacted]" },
        })
    );
    assert_eq!(argument.json()["value"], "[redacted]");
    placeholder.assert_error_mentions("`/mcp/servers/local/");
    assert_eq!(
        Project::read(&workspace).unwrap()["mcp"]["servers"]["local"],
        json!({
            "command": "mcp-local",
            "args": ["--token", "segredo-do-arg"],
            "env": { "API_TOKEN": "segredo-do-env" },
        })
    );
}
