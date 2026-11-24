//! O workspace virtual pela API do runtime (#131, K31 a K38): criar pela lista de membros na
//! setting `workspace.members`, abrir um membro e trabalhar em todos numa thread.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, system_text, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, StopReason, ThreadId, TurnState, WorkspaceKind};
use trama_runtime::{MemberWarning, ModelSpec, Prompt, SANDBOX_SETTING, VirtualWorkspace};

/// Um repositório git com um commit.
pub fn repo(path: &Path) {
    fs::create_dir_all(path).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "inicio",
        ],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(path)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap();
        assert!(status.success());
    }
}

/// Dois membros em lugares diferentes: `trama`, com git, e `api`, sem.
pub struct Members {
    pub trama: PathBuf,
    pub api: PathBuf,
}

impl Members {
    pub fn new(env: &Env) -> Self {
        let base = fs::canonicalize(env.dir.path()).unwrap();
        let trama = base.join("Projects/trama");
        repo(&trama);
        let api = base.join("work/api");
        fs::create_dir_all(&api).unwrap();
        Self { trama, api }
    }

    pub fn list(&self) -> Vec<(String, PathBuf)> {
        vec![
            ("trama".to_owned(), self.trama.clone()),
            ("api".to_owned(), self.api.clone()),
        ]
    }
}

pub async fn create(env: &Env, members: &Members) -> VirtualWorkspace {
    env.runtime
        .create_virtual_workspace("espalhado", &members.list())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn creating_a_virtual_workspace_writes_the_members_setting_in_the_managed_folder() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);

    let created = create(&env, &members).await;

    assert_eq!(created.warnings, []);
    let workspace = &created.opened.workspace;
    assert_eq!(workspace.kind, WorkspaceKind::Virtual);
    let managed = fs::canonicalize(env.instance().join("workspaces"))
        .unwrap()
        .join(workspace.id.to_string());
    assert_eq!(created.opened.checkout.root, managed);
    assert_eq!(created.settings, managed.join(".trama/settings.json"));
    let written: Value = serde_json::from_slice(&fs::read(&created.settings).unwrap()).unwrap();
    assert_eq!(
        written["workspace"]["members"],
        json!({
            "trama": members.trama.display().to_string(),
            "api": members.api.display().to_string(),
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_member_reads_the_setting_again_and_points_at_the_virtual_root() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    let created = create(&env, &members).await;
    let other = fs::canonicalize(env.dir.path()).unwrap().join("work/web");
    fs::create_dir_all(&other).unwrap();
    let settings = json!({ "workspace": { "members": {
        "trama": members.trama,
        "web": "~/../work/web",
    } } });
    fs::write(&created.settings, settings.to_string()).unwrap();
    // O `~/` vale a pasta home do runtime.
    fs::create_dir_all(env.home()).unwrap();

    let opened = env.runtime.open_workspace(&members.trama).await.unwrap();

    assert_eq!(opened.opened.workspace.id, created.opened.workspace.id);
    assert_eq!(opened.virtual_root, Some(created.opened.checkout.id));
    assert_eq!(opened.member_warnings, []);
    let listed = env
        .other_connection()
        .members(created.opened.workspace.id)
        .unwrap();
    let aliases: Vec<(&str, &Path)> = listed
        .iter()
        .map(|member| (member.alias.as_str(), member.root.as_path()))
        .collect();
    assert_eq!(
        aliases,
        [("trama", members.trama.as_path()), ("web", other.as_path())]
    );
    let left = env.runtime.open_workspace(&members.api).await.unwrap();
    assert_eq!(left.virtual_root, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_member_comes_back_as_a_warning_with_the_reason() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let base = fs::canonicalize(env.dir.path()).unwrap();
    let mono = base.join("mono");
    repo(&mono.join("lib"));
    env.runtime.open_workspace(&mono).await.unwrap();

    let created = env
        .runtime
        .create_virtual_workspace("espalhado", &[("lib".to_owned(), mono.join("lib"))])
        .await
        .unwrap();

    assert!(
        matches!(&created.warnings[..], [MemberWarning::Refused { alias, .. }] if alias == "lib"),
        "{:?}",
        created.warnings
    );
}

/// O resultado gravado de cada chamada da thread, pelo id.
fn answers(env: &Env, thread: ThreadId) -> Vec<(String, String, bool)> {
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Some((tool_use_id.clone(), content.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

fn answer<'a>(answers: &'a [(String, String, bool)], id: &str) -> (&'a str, bool) {
    answers.iter().find(|(call, _, _)| call == id).map_or_else(
        || panic!("a chamada {id} não tem resultado: {answers:?}"),
        |(_, content, error)| (content.as_str(), *error),
    )
}

/// Roda um turno numa thread nova na raiz do workspace virtual, com `trama` como principal, em
/// que o modelo faz as chamadas dadas, `(id, tool, input)`, numa resposta só.
async fn turn(
    env: &Env,
    server: &TestServer,
    created: &VirtualWorkspace,
    calls: &[(&str, &str, Value)],
) -> ThreadId {
    let blocks: String = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, input))| tool_use_block(index, id, name, input))
        .collect();
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let primary = env
        .other_connection()
        .members(created.opened.workspace.id)
        .unwrap()
        .into_iter()
        .find(|member| member.alias == "trama")
        .unwrap()
        .checkout;
    let handle = env
        .runtime
        .start_thread_with_primary(
            created.opened.checkout.id,
            Some(primary),
            Prompt::text("Oi"),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    thread
}

#[tokio::test(flavor = "multi_thread")]
async fn a_virtual_thread_reads_edits_lists_and_searches_every_member_by_alias_or_absolute_path() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    fs::write(members.trama.join("README.md"), "trama agulha\n").unwrap();
    fs::create_dir_all(members.api.join("src")).unwrap();
    fs::write(members.api.join("src/x.rs"), "fn agulha() {}\n").unwrap();
    let outside = fs::canonicalize(env.dir.path()).unwrap().join("fora.txt");
    fs::write(&outside, "agulha de fora\n").unwrap();
    let created = create(&env, &members).await;

    let thread = turn(
        &env,
        &server,
        &created,
        &[
            ("read", "read_file", json!({ "path": "trama/README.md" })),
            (
                "absolute",
                "read_file",
                json!({ "path": members.api.join("src/x.rs") }),
            ),
            (
                "edit",
                "edit_file",
                json!({ "path": "api/src/x.rs", "edits": [{ "old_string": "fn agulha() {}", "new_string": "fn agulha() { 1 }" }] }),
            ),
            ("list", "list_directory", json!({ "path": "." })),
            ("grep", "grep", json!({ "pattern": "agulha", "output_mode": "files" })),
            ("outside", "read_file", json!({ "path": outside })),
            ("escape", "read_file", json!({ "path": "trama/../../fora.txt" })),
        ],
    )
    .await;

    let answers = answers(&env, thread);
    let (read, failed) = answer(&answers, "read");
    assert!(!failed && read.contains("trama agulha"), "{read}");
    let (absolute, failed) = answer(&answers, "absolute");
    assert!(!failed && absolute.contains("fn agulha"), "{absolute}");
    let (edit, failed) = answer(&answers, "edit");
    assert!(!failed, "{edit}");
    assert_eq!(
        fs::read_to_string(members.api.join("src/x.rs")).unwrap(),
        "fn agulha() { 1 }\n"
    );
    let (list, failed) = answer(&answers, "list");
    assert!(!failed, "{list}");
    assert_eq!(list, "api/\ntrama/\n");
    let (grep, failed) = answer(&answers, "grep");
    assert!(!failed, "{grep}");
    assert!(grep.contains("api/src/x.rs"), "{grep}");
    assert!(grep.contains("trama/README.md"), "{grep}");
    assert!(!grep.contains("fora"), "{grep}");
    for refused in ["outside", "escape"] {
        let (content, failed) = answer(&answers, refused);
        assert!(failed, "{content}");
        assert!(content.contains("outside the members"), "{content}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_starts_in_the_primary_member_and_reaches_the_others_by_alias() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    let created = create(&env, &members).await;

    let thread = turn(
        &env,
        &server,
        &created,
        &[(
            "pwd",
            "terminal",
            json!({ "command": "pwd -P; cd api >/dev/null && pwd -P" }),
        )],
    )
    .await;

    let answers = answers(&env, thread);
    let (shown, failed) = answer(&answers, "pwd");
    assert!(!failed, "{shown}");
    let expected = format!("{}\n{}", members.trama.display(), members.api.display());
    assert!(shown.contains(&expected), "{shown}");
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_sandbox_writes_in_every_member_and_nowhere_else() {
    let server = TestServer::start().await;
    let scratch = tempfile::tempdir().unwrap();
    let temp = fs::canonicalize(scratch.path()).unwrap();
    let env = Env::with(&server, move |options| {
        options
            .with_temp_dir(temp)
            .with_setting(SANDBOX_SETTING, json!(true))
    })
    .await;
    let members = Members::new(&env);
    let outside = fs::canonicalize(env.dir.path()).unwrap().join("fora");
    fs::create_dir_all(&outside).unwrap();
    let created = create(&env, &members).await;
    let command = format!(
        "echo a > {api}/a.txt; echo b > {trama}/b.txt; echo c > {outside}/c.txt",
        api = members.api.display(),
        trama = members.trama.display(),
        outside = outside.display(),
    );

    turn(
        &env,
        &server,
        &created,
        &[("write", "terminal", json!({ "command": command }))],
    )
    .await;

    assert_eq!(
        fs::read_to_string(members.api.join("a.txt")).unwrap(),
        "a\n"
    );
    assert_eq!(
        fs::read_to_string(members.trama.join("b.txt")).unwrap(),
        "b\n"
    );
    assert!(!outside.join("c.txt").exists());
}

/// O texto do prompt de sistema do primeiro request de conversa.
fn system(server: &TestServer) -> String {
    let request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == "/v1/messages")
        .unwrap();
    system_text(&request.json()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_instructions_skills_and_env_files_of_each_member_hold_in_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    fs::write(members.trama.join("AGENTS.md"), "Regra do trama.\n").unwrap();
    fs::write(members.api.join("AGENTS.md"), "Regra da api.\n").unwrap();
    let skill = members.api.join(".agents/skills/deploy");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: deploy\ndescription: Sobe a api\n---\nCorpo.\n",
    )
    .unwrap();
    let secret = "valor-da-api-0123456789abcdef";
    fs::write(members.api.join(".env"), format!("API_TOKEN={secret}\n")).unwrap();
    let created = create(&env, &members).await;

    let thread = turn(
        &env,
        &server,
        &created,
        &[(
            "env",
            "terminal",
            json!({ "command": "cd api >/dev/null && cat .env" }),
        )],
    )
    .await;

    let prompt = system(&server);
    let first = server
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == "/v1/messages")
        .unwrap()
        .json();
    let paths: Vec<String> = first["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| common::is_checkout_path(message))
        .map(|message| message["content"][0]["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        paths.len(),
        1,
        "o caminho de cada membro vai no bloco (K40): {first}"
    );
    assert!(
        paths[0].contains(&format!(
            "- `trama` -> {} (primary; the terminal starts here)",
            members.trama.display()
        )) && paths[0].contains(&format!("- `api` -> {}\n", members.api.display())),
        "{}",
        paths[0]
    );
    assert!(prompt.contains("Regra do trama."), "{prompt}");
    assert!(prompt.contains("Regra da api."), "{prompt}");
    assert!(prompt.contains("<name>deploy</name>"), "{prompt}");
    assert!(
        prompt.contains("- `trama/`, a git repository, the primary member\n- `api/`\n"),
        "{prompt}"
    );
    assert!(
        !prompt.contains(&members.trama.display().to_string()),
        "o caminho dos membros fica fora do prefixo do cache: {prompt}"
    );
    let answers = answers(&env, thread);
    let (shown, _) = answer(&answers, "env");
    assert!(!shown.contains(secret), "{shown}");
    assert!(shown.contains("API_TOKEN="), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_acp_agent_starts_in_the_primary_member_with_the_others_as_additional_directories() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Oi")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let members = Members::new(&env);
    let created = create(&env, &members).await;
    let api = env
        .other_connection()
        .members(created.opened.workspace.id)
        .unwrap()
        .into_iter()
        .find(|member| member.alias == "api")
        .unwrap()
        .checkout;

    let handle = env
        .runtime
        .start_thread_with_primary(
            created.opened.checkout.id,
            Some(api),
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    finish(handle).await;

    let opened = fake.params("session/new");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0]["cwd"], json!(members.api));
    assert_eq!(opened[0]["additionalDirectories"], json!([members.trama]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_file_reference_finds_a_file_in_any_member_by_its_alias_path() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    fs::create_dir_all(members.api.join("src")).unwrap();
    fs::write(members.api.join("src/rotas.rs"), "fn x() {}\n").unwrap();
    fs::write(members.trama.join("guia.md"), "# Guia\n").unwrap();
    let created = create(&env, &members).await;
    let checkout = created.opened.checkout.id;

    let references = env
        .runtime
        .resolve_references(
            checkout,
            vec![ContentBlock::Text {
                text: "Leia @rotas.rs e @trama/guia.md".to_owned(),
            }],
        )
        .await
        .unwrap();

    assert_eq!(
        references.content,
        [ContentBlock::Text {
            text: format!(
                "Leia [api/src/rotas.rs](worktree://{checkout}/api/src/rotas.rs) e \
                 [trama/guia.md](worktree://{checkout}/trama/guia.md)"
            )
        }]
    );
    let found = env
        .runtime
        .search_files(checkout, "rotas", 5)
        .await
        .unwrap();
    assert_eq!(found[0].path, "api/src/rotas.rs");
}
