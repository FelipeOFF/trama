//! As referências `@` a ambiente e a arquivo pela API do runtime (R13, R19, I39, J04, J30, J32,
//! J49 e a #118): o `@nome` de um ambiente cadastrado vira `trama://env/<nome>`, o `@x` de um
//! arquivo do checkout vira `worktree://<id>/<caminho>`, e o modelo recebe o arquivo só como link,
//! ou como `resource_link` num turno ACP. Nada conecta a um ambiente.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::fakes::Fakes;
use common::mcp::instance_settings;
use common::{Env, PATIENCE, Reply, TestServer, finish, text_blocks, xprotect};
use serde_json::{Value, json};
use trama_core::{CheckoutId, ContentBlock, Role, ThreadId};
use trama_runtime::environments::TurnEnvironment;
use trama_runtime::{ModelSpec, PathIndex, Prompt, RuntimeError};

fn done() -> Reply {
    Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Os ambientes `minha_vps` e `outra` cadastrados nas settings da instância.
fn declare_environments(env: &Env) {
    instance_settings(
        &env.instance(),
        &json!({ "environments": {
            "minha_vps": { "kind": "ssh", "destination": "ana@vps" },
            "outra": { "kind": "docker", "container": "app" },
        } }),
    );
}

/// Um runtime que alcança o `minha_vps` como um container falso, com o checkout remoto do
/// projeto, para um turno que o cita passar pela conferência antes dele; os `hooks` vão nas
/// settings da instância.
async fn reachable(server: &TestServer, hooks: &Value) -> (Env, (Fakes, tempfile::TempDir)) {
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::install(dir.path());
    let path = fakes.path().into_string().unwrap();
    let env = Env::with(server, move |options| {
        options
            .with_env_vars([("PATH", path)])
            .with_remote_binaries(common::fakes::remote_binaries())
    })
    .await;
    let mut settings = json!({ "environments": {
        "minha_vps": { "kind": "docker", "container": "app-1" },
    } });
    if hooks.as_object().is_some_and(|hooks| !hooks.is_empty()) {
        settings["hooks"] = hooks.clone();
    }
    instance_settings(&env.instance(), &settings);
    checkout(&env).await;
    let remote = fakes.remote_home().join("projeto");
    fs::create_dir_all(&remote).unwrap();
    env.runtime
        .set_environment_path(
            env.project(),
            &"minha_vps".parse().unwrap(),
            &remote.display().to_string(),
        )
        .await
        .unwrap();
    (env, (fakes, dir))
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// O projeto com um guia, dois `main.rs`, um arquivo com o nome de um ambiente e um ignorado.
fn files(env: &Env) {
    let project = env.project();
    write(&project, ".gitignore", "segredo.txt\n");
    write(
        &project,
        "docs/guia.md",
        "conteúdo do guia que fica no disco",
    );
    write(&project, "src/main.rs", "fn main() {}");
    write(&project, "crates/a/src/main.rs", "fn main() {}");
    write(&project, "minha_vps", "um arquivo com o nome do ambiente");
    write(&project, "segredo.txt", "ignorado");
}

/// O checkout do projeto aberto como workspace e a raiz dele.
async fn checkout(env: &Env) -> (CheckoutId, PathBuf) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    (opened.opened.checkout.id, opened.opened.checkout.root)
}

/// O texto gravado da primeira mensagem da pessoa na thread.
fn recorded_prompt(env: &Env, thread: ThreadId) -> String {
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let message = common::conversation(&transcript.turns[0].messages)
        .into_iter()
        .find(|message| message.role == Role::User)
        .unwrap();
    message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// O prompt depois da resolução das referências, pela API do runtime.
async fn resolved(env: &Env, text: &str) -> Result<String, RuntimeError> {
    let (checkout, _) = checkout(env).await;
    let references = env
        .runtime
        .resolve_references(checkout, text_blocks(text))
        .await?;
    match references.content.as_slice() {
        [ContentBlock::Text { text }] => Ok(text.clone()),
        other => panic!("o prompt mudou de forma: {other:?}"),
    }
}

fn named(name: &str) -> TurnEnvironment {
    TurnEnvironment::Named(name.parse().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_at_opens_a_reference_only_at_a_line_start_or_after_a_space() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    declare_environments(&env);

    let text = resolved(&env, "@minha_vps e ana@exemplo.com\nveja @outra.")
        .await
        .unwrap();

    assert_eq!(
        text,
        "[@minha_vps](trama://env/minha_vps) e ana@exemplo.com\nveja [@outra](trama://env/outra)."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_exact_name_of_an_environment_wins_over_a_file_with_the_same_name() {
    let server = TestServer::start().await;
    server.reply(done());
    let (env, _fakes) = reachable(&server, &json!({})).await;
    files(&env);

    let (_, outcome) = finish(env.start("Deploya em @minha_vps").await).await;

    assert_eq!(
        recorded_prompt(&env, outcome.turn.thread_id),
        "Deploya em [@minha_vps](trama://env/minha_vps)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn localmachine_is_an_environment_without_a_declaration() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (checkout, _) = checkout(&env).await;

    let references = env
        .runtime
        .resolve_references(checkout, text_blocks("Rode em @localmachine"))
        .await
        .unwrap();

    assert_eq!(
        references.content,
        text_blocks("Rode em [@localmachine](trama://env/localmachine)")
    );
    assert_eq!(references.environments, [TurnEnvironment::Local]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exact_path_or_the_end_of_a_single_path_becomes_a_worktree_link() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    files(&env);
    let (checkout, _) = checkout(&env).await;

    let text = resolved(&env, "Leia @src/main.rs e @guia.md, depois @./docs/guia.md")
        .await
        .unwrap();

    assert_eq!(
        text,
        format!(
            "Leia [src/main.rs](worktree://{checkout}/src/main.rs) e \
             [docs/guia.md](worktree://{checkout}/docs/guia.md), depois \
             [docs/guia.md](worktree://{checkout}/docs/guia.md)"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn several_candidates_refuse_the_prompt_with_the_best_ones_and_nothing_is_recorded() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    files(&env);
    let (checkout, _) = checkout(&env).await;

    let refused = env
        .runtime
        .start_thread(checkout, Prompt::text("Leia @main.rs"))
        .await
        .unwrap_err();

    match &refused {
        RuntimeError::AmbiguousReference {
            reference,
            candidates,
        } => {
            assert_eq!(reference, "main.rs");
            assert_eq!(candidates, &["src/main.rs", "crates/a/src/main.rs"]);
        }
        other => panic!("não é uma referência ambígua: {other:?}"),
    }
    assert!(refused.is_usage());
    assert!(
        refused.to_string().contains("crates/a/src/main.rs"),
        "{refused}"
    );
    assert!(server.requests().is_empty());
    let workspace = env.runtime.open_workspace(env.project()).await.unwrap();
    let threads = env
        .runtime
        .threads(workspace.opened.workspace.id)
        .await
        .unwrap();
    assert!(threads.is_empty(), "{threads:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_is_only_similar_or_ignored_stays_as_text() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    files(&env);

    let text = resolved(&env, "Sobre @gia, @ain.rs, @fulano e @segredo.txt")
        .await
        .unwrap();

    assert_eq!(text, "Sobre @gia, @ain.rs, @fulano e @segredo.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prefixes_force_the_kind_and_a_forced_one_without_a_match_is_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    declare_environments(&env);
    files(&env);
    let (checkout, _) = checkout(&env).await;

    let text = resolved(&env, "@file:minha_vps e @env:outra")
        .await
        .unwrap();
    assert_eq!(
        text,
        format!("[minha_vps](worktree://{checkout}/minha_vps) e [@outra](trama://env/outra)")
    );

    let environment = resolved(&env, "Em @env:guia.md").await.unwrap_err();
    assert!(
        matches!(&environment, RuntimeError::UnknownEnvironmentReference { name } if name == "guia.md"),
        "{environment:?}"
    );
    assert!(
        environment.to_string().contains("ambiente"),
        "{environment}"
    );
    assert!(environment.is_usage());

    let file = resolved(&env, "Leia @file:outra").await.unwrap_err();
    assert!(
        matches!(&file, RuntimeError::UnmatchedFileReference { path } if path == "outra"),
        "{file:?}"
    );
    assert!(file.to_string().contains("arquivo"), "{file}");
    assert!(file.is_usage());

    let ambiguous = resolved(&env, "Leia @file:main.rs").await.unwrap_err();
    assert!(
        matches!(ambiguous, RuntimeError::AmbiguousReference { .. }),
        "{ambiguous:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_resolution_gives_the_cited_environments_in_order_and_the_main_one() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    declare_environments(&env);
    files(&env);
    let (checkout, _) = checkout(&env).await;

    let cited = env
        .runtime
        .resolve_references(
            checkout,
            text_blocks("@outra, @guia.md, @minha_vps, @outra e @localmachine"),
        )
        .await
        .unwrap();
    let none = env
        .runtime
        .resolve_references(checkout, text_blocks("Leia @guia.md"))
        .await
        .unwrap();

    assert_eq!(
        cited.environments,
        [named("outra"), named("minha_vps"), TurnEnvironment::Local]
    );
    assert_eq!(cited.principal(), named("outra"));
    assert_eq!(none.environments, []);
    assert_eq!(none.principal(), TurnEnvironment::Local);
    // Fora o link no texto, a resolução não grava nada: nem o estado de um ambiente.
    assert!(
        env.other_connection()
            .environment_states()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_gets_the_cited_file_only_as_a_link() {
    let server = TestServer::start().await;
    server.reply(done());
    let env = Env::new(&server).await;
    files(&env);
    let (checkout, _) = checkout(&env).await;

    finish(env.start("Resuma @guia.md").await).await;

    let body = common::without_checkout_path(&server.requests()[0].json());
    let messages = body["messages"].as_array().unwrap();
    let prompt = messages.iter().rev().find(|m| m["role"] == "user").unwrap();
    assert_eq!(
        prompt["content"],
        json!([{"type": "text",
                "text": format!("Resuma [docs/guia.md](worktree://{checkout}/docs/guia.md)")}])
    );
    assert!(
        !body.to_string().contains("conteúdo do guia"),
        "o conteúdo do arquivo foi ao modelo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_turn_gets_the_cited_file_as_a_resource_link() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    files(&env);
    let (checkout, root) = checkout(&env).await;

    let handle = env
        .runtime
        .start_thread(
            checkout,
            Prompt::text("Resuma @guia.md").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    finish(handle).await;

    assert_eq!(
        common::without_path_prompt(&json!(fake.params("session/prompt"))),
        json!([{"sessionId": "sess-1", "prompt": [
            {"type": "text",
             "text": format!("Resuma [docs/guia.md](worktree://{checkout}/docs/guia.md)")},
            {"type": "resource_link", "name": "docs/guia.md",
             "uri": format!("file://{}/docs/guia.md", root.display())},
        ]}])
    );
}

/// Um runtime cujo índice de caminhos só termina de montar quando o teste manda.
struct Held {
    env: Env,
    release: mpsc::Sender<()>,
    started: Arc<AtomicBool>,
}

async fn held(server: &TestServer) -> Held {
    let (release, gate) = mpsc::channel::<()>();
    let gate = Arc::new(Mutex::new(gate));
    let started = Arc::new(AtomicBool::new(false));
    let building = Arc::clone(&started);
    let env = Env::with(server, move |options| {
        options.with_file_index(move |root: &Path| {
            building.store(true, Ordering::SeqCst);
            let _ = gate.lock().unwrap().recv();
            PathIndex::build(root)
        })
    })
    .await;
    Held {
        env,
        release,
        started,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_without_a_file_reference_opens_the_turn_without_waiting_for_the_index() {
    let server = TestServer::start().await;
    server.reply(done());
    server.reply(done());
    let Held {
        env,
        release,
        started,
    } = held(&server).await;
    declare_environments(&env);
    files(&env);

    let (_, outcome) = finish(env.start("Olá, @localmachine").await).await;
    assert_eq!(
        recorded_prompt(&env, outcome.turn.thread_id),
        "Olá, [@localmachine](trama://env/localmachine)"
    );
    // O índice começou a montar em segundo plano e continua preso no sinal do teste.
    let waited = Instant::now();
    while !started.load(Ordering::SeqCst) {
        assert!(waited.elapsed() < PATIENCE, "o índice não começou a montar");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    release.send(()).unwrap();
    let (checkout, _) = checkout(&env).await;
    let (_, file) = finish(env.start("Leia @guia.md").await).await;
    assert_eq!(
        recorded_prompt(&env, file.turn.thread_id),
        format!("Leia [docs/guia.md](worktree://{checkout}/docs/guia.md)")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fuzzy_search_of_the_checkout_is_in_the_runtime_api() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    files(&env);
    let (checkout, _) = checkout(&env).await;

    let found = env.runtime.search_files(checkout, "guia", 5).await.unwrap();
    let ignored = env
        .runtime
        .search_files(checkout, "segredo", 5)
        .await
        .unwrap();

    assert_eq!(found[0].path, "docs/guia.md");
    assert_eq!(ignored, []);
    let paths: Vec<Value> = env
        .runtime
        .search_files(checkout, "main", 2)
        .await
        .unwrap()
        .into_iter()
        .map(|found| Value::from(found.path))
        .collect();
    assert_eq!(paths, [json!("src/main.rs"), json!("crates/a/src/main.rs")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_prompt_submit_sees_the_prompt_as_typed_without_the_links() {
    let server = TestServer::start().await;
    server.reply(done());
    let scratch = tempfile::tempdir().unwrap();
    let seen = scratch.path().join("prompt.json");
    let script = scratch.path().join("prompt.sh");
    fs::write(
        &script,
        format!("#!/bin/bash\ncat > '{}'\n", seen.display()),
    )
    .unwrap();
    let (env, _fakes) = reachable(
        &server,
        &json!({ "UserPromptSubmit": [{ "hooks": [
            { "type": "command", "command": xprotect::bash(&script) },
        ] }] }),
    )
    .await;
    files(&env);

    let (_, outcome) = finish(env.start("Leia @guia.md em @minha_vps").await).await;

    let input: Value = serde_json::from_slice(&fs::read(&seen).unwrap()).unwrap();
    assert_eq!(input["prompt"], "Leia @guia.md em @minha_vps");
    let (checkout, _) = checkout(&env).await;
    assert_eq!(
        recorded_prompt(&env, outcome.turn.thread_id),
        format!(
            "Leia [docs/guia.md](worktree://{checkout}/docs/guia.md) em \
             [@minha_vps](trama://env/minha_vps)"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mention_search_lists_folders_and_a_chosen_folder_becomes_a_worktree_link() {
    let server = TestServer::start().await;
    server.reply(done());
    let env = Env::new(&server).await;
    files(&env);
    let (checkout, _) = checkout(&env).await;
    let start = env.start("Hi").await;
    let thread = start.thread();
    finish(start).await;

    let found: Vec<String> = env
        .runtime
        .search_thread_entries(thread, "docs", 2)
        .await
        .unwrap()
        .into_iter()
        .map(|found| found.path)
        .collect();
    let text = resolved(
        &env,
        &format!("Look in {}", trama_runtime::exact_file_mention("crates/a/")),
    )
    .await
    .unwrap();

    assert_eq!(found, ["docs/", "docs/guia.md"]);
    assert_eq!(
        text,
        format!("Look in [crates/a/](worktree://{checkout}/crates/a/)")
    );
}
