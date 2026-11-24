//! As edições externas pela API do runtime (#128, K20 a K25, K38 e ADR 0007): antes de cada
//! rodada, o agente recebe no fim do contexto o bloco `<external-edits>` com o que mudou nos
//! arquivos sem ter sido pelas tools de edição dele, com o diff só dos arquivos que ele leu ou
//! editou e a thread do Trama que gravou a mudança, quando foi uma.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use crate::virtual_workspace::{Members, create};

use std::fs;
use std::path::Path;
use std::process::Command;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{compaction_block, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, system_text, tool_use_block, without_cache};
use serde_json::{Value, json};
use trama_core::external::SessionId;
use trama_core::{CheckoutId, ThreadId};
use trama_runtime::{ModelSpec, Prompt, Runtime};

/// O começo do bloco.
const BLOCK: &str = "<external-edits";

fn done() -> Reply {
    Reply::sse(
        message_start("msg_9", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Uma rodada que pede as tools dadas, `(tool, input)`, numa resposta só.
fn calls(tools: &[(&str, Value)]) -> Reply {
    let blocks: String = tools
        .iter()
        .enumerate()
        .map(|(index, (name, input))| {
            tool_use_block(index, &format!("toolu_{name}_{index}"), name, input)
        })
        .collect();
    Reply::sse(message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5))
}

fn read(path: &str) -> (&'static str, Value) {
    ("read_file", json!({ "path": path }))
}

/// O projeto aberto, com o `a.txt`, e o servidor do provider.
struct Scene {
    server: TestServer,
    env: Env,
    checkout: CheckoutId,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self::around(server, env).await
    }

    async fn around(server: TestServer, env: Env) -> Self {
        fs::write(env.project().join("a.txt"), "um\ndois\n").unwrap();
        let checkout = env
            .runtime
            .open_workspace(env.project())
            .await
            .unwrap()
            .opened
            .checkout
            .id;
        Self {
            server,
            env,
            checkout,
        }
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.env.project().join(path), text).unwrap();
    }

    /// Começa uma thread com o prompt e espera o turno fechar.
    async fn start(&self, prompt: &str) -> ThreadId {
        let handle = self
            .env
            .runtime
            .start_thread(self.checkout, Prompt::text(prompt))
            .await
            .unwrap();
        let thread = handle.thread();
        finish(handle).await;
        thread
    }

    /// Mais um turno na thread, pelo runtime dado, até ele fechar.
    async fn again_in(&self, runtime: &Runtime, thread: ThreadId, prompt: &str) {
        let handle = runtime
            .prompt_thread(thread, Prompt::text(prompt))
            .await
            .unwrap()
            .started()
            .unwrap();
        finish(handle).await;
    }

    async fn again(&self, thread: ThreadId, prompt: &str) {
        self.again_in(&self.env.runtime, thread, prompt).await;
    }

    /// Os corpos dos requests de conversa, sem os de título.
    fn requests(&self) -> Vec<Value> {
        self.server
            .requests()
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/messages")
            .filter(|request| !common::server::is_title_request(request))
            .map(common::Recorded::json)
            .collect()
    }

    /// Como a thread aparece no bloco das outras: o título, ou o começo do id.
    fn named(&self, thread: ThreadId) -> String {
        let title = self.env.other_connection().thread(thread).unwrap().title;
        title.unwrap_or_else(|| thread.to_string()[..8].to_owned())
    }
}

/// Os textos do request que trazem um bloco, na ordem.
fn block_texts(body: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for message in body["messages"].as_array().unwrap() {
        let content = &message["content"];
        let texts: Vec<&str> = match content {
            Value::String(text) => vec![text.as_str()],
            Value::Array(items) => items
                .iter()
                .filter_map(|item| item["text"].as_str())
                .collect(),
            _ => Vec::new(),
        };
        found.extend(
            texts
                .into_iter()
                .filter(|text| text.contains(BLOCK))
                .map(str::to_owned),
        );
    }
    found
}

/// O único bloco do request.
fn only_block(body: &Value) -> String {
    let texts = block_texts(body);
    assert_eq!(texts.len(), 1, "{body}");
    texts[0].clone()
}

/// Roda o git na pasta, sem as configurações nem o repositório de quem roda os testes.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Teste")
        .env("GIT_AUTHOR_EMAIL", "teste@example.com")
        .env("GIT_COMMITTER_NAME", "Teste")
        .env("GIT_COMMITTER_EMAIL", "teste@example.com")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_of_the_thread_itself_changing_a_file_it_read_comes_with_the_diff() {
    let scene = Scene::new().await;
    scene.server.reply(calls(&[read("a.txt")]));
    scene.server.reply(calls(&[(
        "terminal",
        json!({ "command": "printf 'um\\nDOIS\\n' > a.txt" }),
    )]));
    scene.server.reply(done());

    scene.start("Oi").await;

    let requests = scene.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(block_texts(&requests[0]), Vec::<String>::new());
    assert_eq!(block_texts(&requests[1]), Vec::<String>::new());
    let block = only_block(&requests[2]);
    assert!(
        block.ends_with(
            "<external-edits>\n<edited file=\"a.txt\">\n@@ -1,2 +1,2 @@\n um\n-dois\n+DOIS\n\
             </edited>\n</external-edits>"
        ),
        "{block}"
    );
    assert!(
        system_text(&requests[0])
            .unwrap()
            .contains("## External edits\n\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_another_thread_names_it_and_the_threads_own_edit_stays_out() {
    let scene = Scene::new().await;
    scene.server.reply(calls(&[read("a.txt")]));
    scene.server.reply(done());
    scene.server.reply(calls(&[(
        "edit_file",
        json!({ "path": "a.txt", "edits": [{ "old_string": "dois", "new_string": "2" }] }),
    )]));
    scene.server.reply(done());
    scene.server.reply(done());

    let reader = scene.start("Leia").await;
    let writer = scene.start("Edite").await;
    scene.again(reader, "E agora?").await;

    let requests = scene.requests();
    assert_eq!(requests.len(), 5);
    assert_eq!(
        block_texts(&requests[3]),
        Vec::<String>::new(),
        "a edição da própria tool não volta para quem editou"
    );
    let block = only_block(&requests[4]);
    let name = scene.named(writer);
    assert!(
        block.ends_with(&format!(
            "<edited file=\"a.txt\" thread=\"{name}\">\n@@ -1,2 +1,2 @@\n um\n-dois\n+2\n\
             </edited>\n</external-edits>"
        )),
        "{block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_with_external_edits_off_still_shows_up_as_the_author_of_its_edits() {
    let scene = Scene::new().await;
    let settings = scene.env.runtime.instance().settings();
    scene.server.reply(calls(&[read("a.txt")]));
    scene.server.reply(done());
    scene.server.reply(calls(&[(
        "edit_file",
        json!({ "path": "a.txt", "edits": [{ "old_string": "dois", "new_string": "2" }] }),
    )]));
    scene.server.reply(done());
    scene.server.reply(done());

    let reader = scene.start("Leia").await;
    fs::write(
        &settings,
        json!({ "external_edits": { "enabled": false } }).to_string(),
    )
    .unwrap();
    let writer = scene.start("Edite").await;
    fs::write(&settings, json!({}).to_string()).unwrap();
    scene.again(reader, "E agora?").await;

    let block = only_block(&scene.requests()[4]);
    let name = scene.named(writer);
    assert!(
        block.contains(&format!("<edited file=\"a.txt\" thread=\"{name}\">")),
        "a gravação da tool fica marcada com a setting desligada: {block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inner_repository_of_the_root_has_its_own_head_and_block() {
    let scene = Scene::new().await;
    let api = scene.env.project().join("api");
    fs::create_dir_all(&api).unwrap();
    fs::write(api.join("b.txt"), "b\n").unwrap();
    git(&api, &["init", "-q", "-b", "main"]);
    git(&api, &["add", "b.txt"]);
    git(&api, &["commit", "-q", "-m", "primeiro"]);
    let from = git(&api, &["rev-parse", "HEAD"]);
    let checkout = scene
        .env
        .runtime
        .open_workspace(scene.env.project())
        .await
        .unwrap()
        .opened
        .checkout
        .id;
    scene.server.reply(done());
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("Oi"))
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    git(&api, &["checkout", "-q", "-b", "feat"]);
    fs::write(api.join("b.txt"), "B\n").unwrap();
    git(&api, &["commit", "-q", "-am", "segundo"]);
    let to = git(&api, &["rev-parse", "HEAD"]);
    scene.write("fora.txt", "fora\n");
    scene.again(thread, "E agora?").await;

    let texts = block_texts(&scene.requests()[1]);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(
        texts[0].ends_with(&format!(
            "<external-edits>\n<created>\nfora.txt\n</created>\n</external-edits>\n\
             <external-edits repository=\"api\">\n<git-head-moved from-branch=\"main\" \
             to-branch=\"feat\" from-commit=\"{}\" to-commit=\"{}\" edited=\"1\" created=\"0\" \
             deleted=\"0\" renamed=\"0\"/>\n</external-edits>",
            &from[..12],
            &to[..12]
        )),
        "{}",
        texts[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_a_child_thread_reaches_the_mother_with_the_child_as_author() {
    let scene = Scene::new().await;
    scene.server.reply(calls(&[read("a.txt")]));
    scene.server.reply(done());
    scene.server.reply(calls(&[(
        "edit_file",
        json!({ "path": "a.txt", "edits": [{ "old_string": "dois", "new_string": "2" }] }),
    )]));
    scene.server.reply(done());
    scene.server.reply(done());

    let mother = scene.start("Leia").await;
    let mut other = scene.env.other_connection();
    let version = other.thread(mother).unwrap().mutation_version;
    let child = other
        .child_thread(mother, &SessionId::new("sub-1"), version)
        .unwrap();
    let version = other.thread(child.id).unwrap().mutation_version;
    other
        .rename_thread(child.id, Some("Revisora"), version)
        .unwrap();
    drop(other);
    scene.again(child.id, "Edite").await;
    scene.again(mother, "E agora?").await;

    let requests = scene.requests();
    let block = only_block(requests.last().unwrap());
    assert!(
        block.contains("<edited file=\"a.txt\" thread=\"Revisora\">"),
        "a edição da filha é externa para a mãe, com a autoria (K24): {block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn files_never_read_and_created_deleted_or_renamed_files_go_by_name() {
    let scene = Scene::new().await;
    scene.write("b.txt", "b\n");
    scene.write("c.txt", "c\n");
    scene.write("d.txt", "d\n");
    scene.server.reply(done());
    scene.server.reply(done());

    let thread = scene.start("Oi").await;
    scene.write("b.txt", "B\n");
    scene.write("novo.txt", "novo\n");
    fs::remove_file(scene.env.project().join("c.txt")).unwrap();
    fs::rename(
        scene.env.project().join("d.txt"),
        scene.env.project().join("e.txt"),
    )
    .unwrap();
    scene.again(thread, "E agora?").await;

    let requests = scene.requests();
    assert_eq!(block_texts(&requests[0]), Vec::<String>::new());
    let block = only_block(&requests[1]);
    assert!(
        block.ends_with(
            "<external-edits>\n<edited file=\"b.txt\"/>\n<created>\nnovo.txt\n</created>\n\
             <deleted>\nc.txt\n</deleted>\n<renamed>\nd.txt -> e.txt\n</renamed>\n\
             </external-edits>"
        ),
        "{block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_past_the_limits_or_generated_goes_by_name() {
    let scene = Scene::new().await;
    fs::write(
        scene.env.runtime.instance().settings(),
        json!({ "external_edits": { "max_file_diff_lines": 2 } }).to_string(),
    )
    .unwrap();
    scene.write("Cargo.lock", "lock 1\n");
    scene.write("grande.txt", "1\n2\n3\n");
    scene.server.reply(calls(&[
        read("Cargo.lock"),
        read("grande.txt"),
        read("a.txt"),
    ]));
    scene.server.reply(done());
    scene.server.reply(done());

    let thread = scene.start("Leia").await;
    scene.write("Cargo.lock", "lock 2\n");
    scene.write("grande.txt", "um\ndois\n3\n");
    scene.write("a.txt", "um\nDOIS\n");
    scene.again(thread, "E agora?").await;

    let block = only_block(&scene.requests()[2]);
    assert!(
        block.ends_with(
            "<external-edits>\n<edited file=\"Cargo.lock\" hunks=\"1\"/>\n\
             <edited file=\"a.txt\">\n@@ -1,2 +1,2 @@\n um\n-dois\n+DOIS\n</edited>\n\
             <edited file=\"grande.txt\" hunks=\"1\"/>\n</external-edits>"
        ),
        "{block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_changes_nothing_goes_and_the_block_keeps_the_cache_prefix() {
    let scene = Scene::new().await;
    for _ in 0..3 {
        scene.server.reply(done());
    }

    let thread = scene.start("Oi").await;
    scene.again(thread, "de novo").await;
    scene.write("a.txt", "outro\n");
    scene.again(thread, "e agora").await;

    let requests = scene.requests();
    let counts: Vec<usize> = requests
        .iter()
        .map(|body| block_texts(body).len())
        .collect();
    assert_eq!(counts, [0, 0, 1]);
    let system: Vec<_> = requests.iter().map(system_text).collect();
    assert!(
        system.windows(2).all(|pair| pair[0] == pair[1]),
        "{system:?}"
    );
    for pair in requests.windows(2) {
        let (before, after) = (without_cache(&pair[0]), without_cache(&pair[1]));
        assert_eq!(
            after[..before.len()],
            before[..],
            "o prefixo do cache fica igual"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn turned_off_nothing_goes_and_turning_it_on_again_starts_a_new_base() {
    let scene = Scene::new().await;
    for _ in 0..3 {
        scene.server.reply(done());
    }
    let settings = scene.env.runtime.instance().settings();

    let thread = scene.start("Oi").await;
    fs::write(
        &settings,
        json!({ "external_edits": { "enabled": false } }).to_string(),
    )
    .unwrap();
    scene.write("a.txt", "outro\n");
    scene.again(thread, "de novo").await;
    fs::write(
        &settings,
        json!({ "external_edits": { "enabled": true } }).to_string(),
    )
    .unwrap();
    scene.again(thread, "e agora").await;

    let requests = scene.requests();
    let counts: Vec<usize> = requests
        .iter()
        .map(|body| block_texts(body).len())
        .collect();
    assert_eq!(counts, [0, 0, 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_base_survives_a_restart_and_a_compaction_and_nothing_is_sent_again() {
    let scene = Scene::new().await;
    scene.server.reply(calls(&[read("a.txt")]));
    scene.server.reply(done());
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &tool_use_block(1, "toolu_1", "read_file", &json!({ "path": "a.txt" }))
            + &message_end("tool_use", 5),
    ));
    scene.server.reply(done());
    scene.server.reply(done());

    let thread = scene.start("Leia").await;
    scene.write("a.txt", "um\nDOIS\n");
    let restarted = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    scene.again_in(&restarted, thread, "Releia").await;
    scene.write("a.txt", "um\nDOIS\ntres\n");
    scene.again_in(&restarted, thread, "E agora?").await;

    let requests = scene.requests();
    assert_eq!(requests.len(), 5, "{requests:?}");
    let after_restart = only_block(&requests[2]);
    assert!(after_restart.contains("-dois\n+DOIS\n"), "{after_restart}");
    assert_eq!(
        block_texts(&requests[3]),
        Vec::<String>::new(),
        "o marcador tirou o bloco do contexto, e ele não volta"
    );
    let after_compaction = only_block(&requests[4]);
    assert!(
        after_compaction.contains("@@ -1,2 +1,3 @@\n um\n DOIS\n+tres\n"),
        "{after_compaction}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_head_says_where_it_went_with_the_counts_instead_of_the_paths() {
    let scene = Scene::new().await;
    let project = scene.env.project();
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["add", "a.txt"]);
    git(&project, &["commit", "-q", "-m", "primeiro"]);
    let from = git(&project, &["rev-parse", "HEAD"]);
    scene.server.reply(done());
    scene.server.reply(done());

    let thread = scene.start("Oi").await;
    git(&project, &["checkout", "-q", "-b", "feat"]);
    scene.write("a.txt", "um\noutro\n");
    scene.write("b.txt", "b\n");
    git(&project, &["add", "a.txt", "b.txt"]);
    git(&project, &["commit", "-q", "-m", "segundo"]);
    let to = git(&project, &["rev-parse", "HEAD"]);
    scene.write("fora.txt", "fora\n");
    scene.again(thread, "E agora?").await;

    let block = only_block(&scene.requests()[1]);
    assert!(
        block.ends_with(&format!(
            "<external-edits>\n<created>\nfora.txt\n</created>\n<git-head-moved \
             from-branch=\"main\" to-branch=\"feat\" from-commit=\"{}\" to-commit=\"{}\" \
             edited=\"1\" created=\"1\" deleted=\"0\" renamed=\"0\"/>\n</external-edits>",
            &from[..12],
            &to[..12]
        )),
        "{block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_member_of_a_virtual_workspace_has_its_own_block() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    let created = create(&env, &members).await;
    server.reply(done());
    server.reply(done());

    let handle = env
        .runtime
        .start_thread(created.opened.checkout.id, Prompt::text("Oi"))
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    fs::write(members.trama.join("x.txt"), "x\n").unwrap();
    fs::write(members.api.join("y.txt"), "y\n").unwrap();
    let handle = env
        .runtime
        .prompt_thread(thread, Prompt::text("E agora?"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let requests: Vec<Value> = server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/messages")
        .filter(|request| !common::server::is_title_request(request))
        .map(common::Recorded::json)
        .collect();
    let block = only_block(&requests[1]);
    assert!(
        block.contains(
            "<external-edits member=\"trama\">\n<created>\ntrama/x.txt\n</created>\n\
             </external-edits>"
        ),
        "{block}"
    );
    assert!(
        block.contains(
            "<external-edits member=\"api\">\n<created>\napi/y.txt\n</created>\n</external-edits>"
        ),
        "{block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_thread_gets_the_block_in_the_text_that_opens_the_turn_without_its_own_writes() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([]);
    let env = Env::with_agent(&server, &fake).await;
    // O agente grava um arquivo no primeiro turno, pelas tools dele.
    fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .write_file(&env.project().join("agente.txt"), "do agente\n")
        .idle("sess-1", "end_turn")
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let scene = Scene::around(server, env).await;

    let handle = scene
        .env
        .runtime
        .start_thread(
            scene.checkout,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    scene.write("fora.txt", "fora\n");
    scene.again(thread, "E agora?").await;

    let prompts = fake.params("session/prompt");
    let text = |n: usize| prompts[n]["prompt"][0]["text"].as_str().unwrap().to_owned();
    assert!(!text(0).contains(BLOCK), "{}", text(0));
    let second = text(1);
    assert!(
        second.starts_with("E agora?\n\n")
            && second
                .ends_with("<external-edits>\n<created>\nfora.txt\n</created>\n</external-edits>"),
        "{second}"
    );
}
