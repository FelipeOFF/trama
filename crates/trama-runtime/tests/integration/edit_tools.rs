//! As tools de edição pela API do runtime (H12, H13): o modelo sem tool call livre edita por
//! trechos com `edit_file`, o modelo com tool call livre manda um patch ao `apply_patch`, e as
//! duas recusam o que não podem gravar sem mexer no disco.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, openai, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, StopReason, ThreadId, TurnState};
use trama_runtime::Prompt;

const CLAUDE: &str = "anthropic/claude-opus-5-5";
const GPT: &str = "openai/gpt-5.5";

/// Um projeto com a Anthropic, sem tool call livre, e a `OpenAI`, com tool call livre, no mesmo
/// servidor roteirizado.
struct Project {
    server: TestServer,
    env: Env,
}

/// O resultado que o modelo recebe de uma chamada.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    content: String,
    is_error: bool,
}

impl Answer {
    fn assert_ok_mentions(&self, expected: &str) {
        assert!(!self.is_error, "a chamada falhou: {self:?}");
        assert!(self.content.contains(expected), "{self:?}");
    }

    /// Falha se a chamada não falhou, se o motivo não cita `expected` ou se não diz que nada foi
    /// editado.
    fn assert_refused(&self, expected: &str) {
        assert!(self.is_error, "a chamada não falhou: {self:?}");
        assert!(self.content.contains(expected), "{self:?}");
        assert!(self.content.contains("No edits were made."), "{self:?}");
    }
}

impl Project {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let variables = [
            ("ANTHROPIC_API_KEY".to_owned(), "chave-anthropic".to_owned()),
            ("ANTHROPIC_BASE_URL".to_owned(), server.base_url()),
            ("OPENAI_API_KEY".to_owned(), "chave-openai".to_owned()),
            ("TRAMA_DISABLE_OPENAI_WEBSOCKET".to_owned(), "1".to_owned()),
        ];
        let env = Env::with(&server, move |options| {
            options.with_env(move |name| {
                variables
                    .iter()
                    .find(|(variable, _)| variable == name)
                    .map(|(_, value)| value.clone())
            })
        })
        .await;
        let settings = json!({ "providers": { "openai": {
            "base_url": server.base_url(),
            "catalog_url": format!("{}/chatgpt", server.base_url()),
        } } });
        fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
        server.always("GET", "/models", openai::listing(&["gpt-5.5"]));
        server.always("GET", "/chatgpt/models", openai::catalog(vec![]));
        Self { server, env }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.env.project().join(relative)
    }

    /// Grava um arquivo no projeto, com as pastas que faltam.
    fn file(&self, relative: &str, content: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.path(relative)).unwrap()
    }

    /// Roda um turno no Claude em que o modelo chama `edit_file` com `input`.
    async fn edit(&self, input: Value) -> Answer {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", "edit_file", &input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let thread = self.turn(CLAUDE).await;
        self.answer(thread, "toolu_1")
    }

    /// Roda um turno no GPT em que o modelo manda `patch` ao `apply_patch`.
    async fn patch(&self, patch: &str) -> Answer {
        let thread = self.patch_thread(patch).await;
        self.answer(thread, "call_1")
    }

    /// Como [`Project::patch`], e devolve a thread.
    async fn patch_thread(&self, patch: &str) -> ThreadId {
        self.server.reply(Reply::sse(
            openai::created("resp_1")
                + &openai::custom_tool_call_item(0, "call_1", "apply_patch", &[patch])
                + &openai::completed("resp_1", json!([]), openai::usage_json(3, 0, 2)),
        ));
        self.server.reply(Reply::sse(
            openai::created("resp_2")
                + &openai::message_item(0, "msg_1", &["Pronto."])
                + &openai::completed(
                    "resp_2",
                    json!([openai::message_json("msg_1", "Pronto.")]),
                    openai::usage_json(3, 0, 2),
                ),
        ));
        self.turn(GPT).await
    }

    /// Roda um turno numa thread nova com o modelo e devolve a thread.
    async fn turn(&self, model: &str) -> ThreadId {
        let opened = self.env.runtime.open_workspace(self.env.project()).await;
        let prompt = Prompt::text("Edite").with_model(model.parse().unwrap());
        let handle = self
            .env
            .runtime
            .start_thread(opened.unwrap().opened.checkout.id, prompt)
            .await
            .unwrap();
        let (_, outcome) = finish(handle).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        outcome.turn.thread_id
    }

    /// O resultado gravado da chamada `id` na thread.
    fn answer(&self, thread: ThreadId, id: &str) -> Answer {
        let transcript = self.env.other_connection().load_transcript(thread).unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| common::conversation(&record.messages))
            .flat_map(|message| &message.content)
            .find_map(|block| match block {
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } if tool_use_id == id => Some(Answer {
                    content: content.clone(),
                    is_error: *is_error,
                }),
                _ => None,
            })
            .expect("a chamada não tem resultado gravado")
    }

    /// Os nomes das tools que o primeiro request do último turno ofereceu ao modelo.
    fn offered(&self, path: &str) -> Vec<String> {
        let request = self
            .server
            .requests()
            .into_iter()
            .rfind(|request| request.method == "POST" && request.path == path)
            .unwrap();
        request.json()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| {
                let kind = tool["type"].as_str().unwrap_or("function");
                format!("{}:{kind}", tool["name"].as_str().unwrap())
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_without_freeform_tool_calls_edits_by_exact_snippets_with_edit_file() {
    let project = Project::new().await;
    project.file(
        "src/conta.rs",
        "fn soma() {\n    1 + 1\n}\n\nfn main() {}\n",
    );

    let edited = project
        .edit(json!({ "path": "src/conta.rs", "edits": [
            { "old_string": "1 + 1", "new_string": "2 + 2" },
            { "old_string": "fn main() {}", "new_string": "fn main() {\n    soma();\n}" },
        ] }))
        .await;

    edited.assert_ok_mentions("src/conta.rs");
    assert_eq!(
        project.read("src/conta.rs"),
        "fn soma() {\n    2 + 2\n}\n\nfn main() {\n    soma();\n}\n"
    );
    let offered = project.offered("/v1/messages");
    assert!(
        offered.contains(&"edit_file:function".to_owned()),
        "{offered:?}"
    );
    assert!(
        !offered.iter().any(|tool| tool.starts_with("apply_patch")),
        "{offered:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_file_creates_a_file_from_an_empty_old_string_with_the_missing_folders() {
    let project = Project::new().await;
    project.file("existente.txt", "já existe\n");

    let created = project
        .edit(json!({ "path": "docs/novo/nota.md", "edits": [
            { "old_string": "", "new_string": "# Nota\n" },
        ] }))
        .await;
    let existing = project
        .edit(json!({ "path": "existente.txt", "edits": [
            { "old_string": "", "new_string": "outro\n" },
        ] }))
        .await;

    created.assert_ok_mentions("docs/novo/nota.md");
    assert_eq!(project.read("docs/novo/nota.md"), "# Nota\n");
    existing.assert_refused("already exists");
    assert_eq!(project.read("existente.txt"), "já existe\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_file_writes_nothing_when_any_edit_does_not_match_exactly_once() {
    let project = Project::new().await;
    let original = "let a = 1;\nlet b = 1;\n";
    project.file("dados.rs", original);
    let edits = |second: Value| {
        json!({ "path": "dados.rs", "edits": [
        { "old_string": "let a", "new_string": "let x" },
        second,
    ] })
    };

    let missing = project
        .edit(edits(
            json!({ "old_string": "let c", "new_string": "let d" }),
        ))
        .await;
    let ambiguous = project
        .edit(edits(json!({ "old_string": "= 1;", "new_string": "= 2;" })))
        .await;
    let unchanged = project
        .edit(edits(
            json!({ "old_string": "let b", "new_string": "let b" }),
        ))
        .await;
    let absent = project
        .edit(json!({ "path": "nada.rs", "edits": [
            { "old_string": "x", "new_string": "y" },
        ] }))
        .await;

    missing.assert_refused("not found");
    ambiguous.assert_refused("2 places");
    unchanged.assert_refused("the same");
    absent.assert_refused("does not exist");
    assert_eq!(project.read("dados.rs"), original);
    assert!(!project.path("nada.rs").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_incomplete_edit_input_is_refused_with_no_edits_were_made() {
    let project = Project::new().await;
    project.file("a.txt", "a\n");

    let without_edits = project.edit(json!({ "path": "a.txt" })).await;
    let half_an_edit = project
        .edit(json!({ "path": "a.txt", "edits": [{ "old_string": "a" }] }))
        .await;
    let no_edit = project.edit(json!({ "path": "a.txt", "edits": [] })).await;
    let half_a_patch = project
        .patch("*** Begin Patch\n*** Update File: a.txt\n@@\n-a\n+b\n")
        .await;

    without_edits.assert_refused("edits");
    half_an_edit.assert_refused("new_string");
    no_edit.assert_refused("edits");
    half_a_patch.assert_refused("End Patch");
    assert_eq!(project.read("a.txt"), "a\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_with_freeform_tool_calls_applies_a_patch_with_apply_patch() {
    let project = Project::new().await;
    project.file(
        "src/app.py",
        "import os\n\ndef greet():\n    print(\"Hi\")\n\ndef bye():\n    print(\"Bye\")\n",
    );
    project.file("velho.txt", "apagar\n");
    project.file("nome.txt", "renomear\n");

    let applied = project
        .patch(
            "*** Begin Patch\n\
             *** Add File: docs/ola.txt\n\
             +Olá\n\
             +mundo\n\
             *** Update File: src/app.py\n\
             @@ def greet():\n\
             -    print(\"Hi\")\n\
             +    print(\"Hello\")\n\
             @@ def bye():\n\
             -    print(\"Bye\")\n\
             +    print(\"See you\")\n\
             *** Delete File: velho.txt\n\
             *** Update File: nome.txt\n\
             *** Move to: pasta/novo.txt\n\
             *** End Patch\n",
        )
        .await;

    applied.assert_ok_mentions("docs/ola.txt");
    assert_eq!(project.read("docs/ola.txt"), "Olá\nmundo\n");
    assert_eq!(
        project.read("src/app.py"),
        "import os\n\ndef greet():\n    print(\"Hello\")\n\ndef bye():\n    print(\"See you\")\n"
    );
    assert!(!project.path("velho.txt").exists());
    assert!(!project.path("nome.txt").exists());
    assert_eq!(project.read("pasta/novo.txt"), "renomear\n");
    let offered = project.offered("/responses");
    assert!(
        offered.contains(&"apply_patch:custom".to_owned()),
        "{offered:?}"
    );
    assert!(
        !offered.iter().any(|tool| tool.starts_with("edit_file")),
        "{offered:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn apply_patch_refuses_stale_content_and_ambiguous_chunks_without_writing_any_file() {
    let project = Project::new().await;
    let repeated = "fn a() {\n    x();\n}\n\nfn b() {\n    x();\n}\n";
    project.file("repetido.rs", repeated);
    project.file("outro.txt", "um\n");

    let stale = project
        .patch(
            "*** Begin Patch\n\
             *** Update File: outro.txt\n\
             @@\n\
             -um\n\
             +dois\n\
             *** Update File: repetido.rs\n\
             @@\n\
             -    y();\n\
             +    z();\n\
             *** End Patch\n",
        )
        .await;
    let ambiguous = project
        .patch(
            "*** Begin Patch\n*** Update File: repetido.rs\n@@\n-    x();\n+    z();\n*** End Patch\n",
        )
        .await;
    let anchored = project
        .patch(
            "*** Begin Patch\n*** Update File: repetido.rs\n@@ fn b() {\n-    x();\n+    z();\n*** End Patch\n",
        )
        .await;

    stale.assert_refused("Stale content");
    ambiguous.assert_refused("@@");
    assert_eq!(project.read("outro.txt"), "um\n");
    anchored.assert_ok_mentions("repetido.rs");
    assert_eq!(
        project.read("repetido.rs"),
        "fn a() {\n    x();\n}\n\nfn b() {\n    z();\n}\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_edit_tools_refuse_version_control_folders_and_symlinks_that_leave_the_checkout() {
    let project = Project::new().await;
    let outside = project.env.dir.path().join("fora");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("segredo.txt"), "segredo\n").unwrap();
    symlink(&outside, project.path("atalho")).unwrap();
    symlink(outside.join("segredo.txt"), project.path("segredo.txt")).unwrap();
    project.file("a.txt", "a\n");
    let create = |path: &str| {
        json!({ "path": path, "edits": [
        { "old_string": "", "new_string": "x\n" },
    ] })
    };

    let git = project.edit(create(".git/hooks/pre-commit")).await;
    let jj = project.edit(create("sub/.JJ/repo")).await;
    let through_folder = project.edit(create("atalho/novo.txt")).await;
    let file_link = project
        .edit(json!({ "path": "segredo.txt", "edits": [
            { "old_string": "segredo", "new_string": "trocado" },
        ] }))
        .await;
    let moved_into_git = project
        .patch("*** Begin Patch\n*** Update File: a.txt\n*** Move to: .git/a.txt\n*** End Patch\n")
        .await;
    let patched_outside = project
        .patch("*** Begin Patch\n*** Add File: atalho/b.txt\n+b\n*** End Patch\n")
        .await;

    git.assert_refused("version control");
    jj.assert_refused("version control");
    through_folder.assert_refused("symlink that leaves the checkout");
    file_link.assert_refused("symlink that leaves the checkout");
    moved_into_git.assert_refused("version control");
    patched_outside.assert_refused("symlink that leaves the checkout");
    assert!(!project.path(".git").exists());
    assert!(!project.path("sub").exists());
    assert_eq!(project.read("a.txt"), "a\n");
    let mut outside_files: Vec<_> = fs::read_dir(&outside)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    outside_files.sort();
    assert_eq!(outside_files, ["segredo.txt"]);
    assert_eq!(
        fs::read_to_string(outside.join("segredo.txt")).unwrap(),
        "segredo\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_patch_call_reaches_a_model_without_freeform_tool_calls_as_a_json_input() {
    let project = Project::new().await;
    let patch = "*** Begin Patch\n*** Add File: a.txt\n+a\n*** End Patch\n";
    let thread = project.patch_thread(patch).await;
    project.answer(thread, "call_1").assert_ok_mentions("a.txt");
    project.server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Ok."]) + &message_end("end_turn", 1),
    ));

    let handle = project
        .env
        .runtime
        .prompt_thread(
            thread,
            Prompt::text("E agora?").with_model(CLAUDE.parse().unwrap()),
        )
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let request = common::without_checkout_path(&project.server.requests().last().unwrap().json());
    assert_eq!(
        request["messages"][1]["content"][0],
        json!({
            "type": "tool_use", "id": "call_1", "name": "apply_patch",
            "input": { "input": patch }
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn apply_patch_refuses_sections_that_do_not_fit_the_files_as_they_are() {
    let project = Project::new().await;
    project.file("a.txt", "a\n");
    project.file("b.txt", "b\n");
    let patch = |body: &str| format!("*** Begin Patch\n{body}*** End Patch\n");

    let add_existing = project.patch(&patch("*** Add File: a.txt\n+x\n")).await;
    let delete_missing = project.patch(&patch("*** Delete File: nada.txt\n")).await;
    let twice = project
        .patch(&patch(
            "*** Update File: a.txt\n@@\n-a\n+x\n*** Update File: b.txt\n*** Move to: a.txt\n",
        ))
        .await;
    let onto_existing = project
        .patch(&patch("*** Update File: a.txt\n*** Move to: b.txt\n"))
        .await;
    let second_creation = project
        .edit(json!({ "path": "a.txt", "edits": [
            { "old_string": "a", "new_string": "x" },
            { "old_string": "", "new_string": "y" },
        ] }))
        .await;

    add_existing.assert_refused("already exists");
    delete_missing.assert_refused("does not exist");
    twice.assert_refused("more than one section");
    onto_existing.assert_refused("already exists");
    second_creation.assert_refused("empty `old_string`");
    assert_eq!(project.read("a.txt"), "a\n");
    assert_eq!(project.read("b.txt"), "b\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_patch_that_fails_while_writing_says_what_was_applied_and_what_was_not() {
    let project = Project::new().await;
    project.file("arquivo.txt", "não é pasta\n");
    project.file("velho.txt", "fica\n");
    project.file("pkg/AGENTS.md", "Rules for the changed folder.");

    let partial = project
        .patch(
            "*** Begin Patch\n*** Add File: pkg/ok.txt\n+ok\n*** Add File: arquivo.txt/dentro.txt\n\
             +x\n*** Delete File: velho.txt\n*** End Patch\n",
        )
        .await;

    assert!(partial.is_error, "{partial:?}");
    assert!(
        partial.content.starts_with("Partially applied patch"),
        "{partial:?}"
    );
    assert!(
        partial.content.contains("Applied:\nA pkg/ok.txt\n"),
        "{partial:?}"
    );
    assert!(
        partial.content.contains("Not applied:\nD velho.txt"),
        "{partial:?}"
    );
    assert!(
        partial.content.contains("Rules for the changed folder."),
        "{partial:?}"
    );
    assert_eq!(project.read("pkg/ok.txt"), "ok\n");
    assert_eq!(project.read("velho.txt"), "fica\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_patch_refuses_multiple_sections_for_the_same_real_file() {
    let project = Project::new().await;
    project.file("a.txt", "a\nb\n");
    symlink(project.path("a.txt"), project.path("alias.txt")).unwrap();
    for alias in ["./a.txt", "alias.txt"] {
        let answer = project
            .patch(&format!(
                "*** Begin Patch\n*** Update File: a.txt\n@@\n-a\n+A\n\
             *** Update File: {alias}\n@@\n-b\n+B\n*** End Patch\n"
            ))
            .await;

        answer.assert_refused("more than one section");
        assert_eq!(project.read("a.txt"), "a\nb\n");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_that_leave_the_file_unchanged_are_not_successful() {
    let project = Project::new().await;
    project.file("a.txt", "a\n");
    let reversed = project
        .edit(json!({ "path": "a.txt", "edits": [
        { "old_string": "a", "new_string": "b" },
        { "old_string": "b", "new_string": "a" },
    ] }))
        .await;
    let empty = project
        .patch("*** Begin Patch\n*** Update File: a.txt\n@@\n*** End Patch\n")
        .await;
    let same = project
        .patch("*** Begin Patch\n*** Update File: a.txt\n@@\n-a\n+a\n*** End Patch\n")
        .await;

    for answer in [reversed, empty, same] {
        answer.assert_refused("unchanged");
    }
    assert_eq!(project.read("a.txt"), "a\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn apply_patch_called_with_a_json_input_asks_for_the_patch_as_text() {
    let project = Project::new().await;
    project.server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::function_call_item(0, "call_1", "apply_patch", &["{\"patch\":\"x\"}"])
            + &openai::completed("resp_1", json!([]), openai::usage_json(3, 0, 2)),
    ));
    project.server.reply(Reply::sse(
        openai::created("resp_2")
            + &openai::completed("resp_2", json!([]), openai::usage_json(3, 0, 2)),
    ));

    let thread = project.turn(GPT).await;

    project
        .answer(thread, "call_1")
        .assert_refused("plain text");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_that_leaves_the_settings_invalid_gives_the_problems_back_to_the_model() {
    let project = Project::new().await;
    project.file(
        ".trama/settings.json",
        r#"{ "sandbox": { "enabled": false } }"#,
    );
    let file = fs::canonicalize(project.path(".trama/settings.json")).unwrap();

    let valid = project
        .edit(json!({ "path": ".trama/settings.json", "edits": [
            { "old_string": "false", "new_string": "true" },
        ] }))
        .await;
    let edited = project
        .edit(json!({ "path": ".trama/settings.json", "edits": [
            { "old_string": "\"enabled\"", "new_string": "\"enable\"" },
        ] }))
        .await;
    let patched = project
        .patch(
            "*** Begin Patch\n*** Update File: .trama/settings.json\n@@\n-{ \"sandbox\": { \
             \"enable\": true } }\n+{ \"model\": \n*** End Patch",
        )
        .await;

    assert_eq!(
        valid,
        Answer {
            content: "Edited `.trama/settings.json` with 1 edits.".to_owned(),
            is_error: false,
        }
    );
    edited.assert_ok_mentions("a chave `enable` não existe");
    edited.assert_ok_mentions(&file.display().to_string());
    edited.assert_ok_mentions("Trama keeps using the last valid version");
    patched.assert_ok_mentions("não são um objeto JSON");
    patched.assert_ok_mentions(&file.display().to_string());
}
