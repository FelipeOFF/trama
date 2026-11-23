//! O marcador de valor redigido nas tools de arquivo pela API do runtime (J38, J51): o
//! `[redacted:…]` que o modelo copia da leitura redigida volta ao valor no `edit_file` e no
//! `apply_patch`, pela ordem das ocorrências no arquivo; um marcador sem correspondência recusa a
//! edição sem gravar nada e diz como um comando obtém o valor. No `terminal` e no MCP o marcador
//! passa literal.
//!
//! Os valores são falsos e, fora o token da AWS, não casam com os padrões de token embutidos.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, openai, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, StopReason, ThreadId, TurnState};
use trama_runtime::Prompt;

const CLAUDE: &str = "anthropic/claude-opus-5-5";
const GPT: &str = "openai/gpt-5.5";

/// O valor de `API_TOKEN` no `.env` e o dele no `.env.local`.
const FIRST: &str = "valor-um-do-token";
const SECOND: &str = "valor-dois-do-token";
/// O valor de `API_TOKEN` num `.env.prod`, que só alguns testes escrevem.
const THIRD: &str = "valor-tres-do-token";
const DB_PASSWORD: &str = "senha-do-banco-local";
const SENTRY: &str = "token-do-sentry-local";
const VAULT: &str = "valor-do-cofre-123";
const PROCESS: &str = "token-do-processo-1";
const AWS_SECRET: &str = "segredo-aws-da-home";

fn aws_key() -> String {
    ["AKIA", "ABCDEFGHIJ234567"].concat()
}

/// Um projeto com a Anthropic, que edita pelo `edit_file`, e a `OpenAI`, que manda patches ao
/// `apply_patch`, no mesmo servidor roteirizado, com um segredo no cofre, uma variável de segredo
/// no processo, um arquivo de credencial na home e os `.env*` e o `mise.toml` no checkout.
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
    fn assert_ok(&self) {
        assert!(!self.is_error, "a chamada falhou: {self:?}");
    }

    /// Falha se a chamada não falhou, se não diz que o marcador é um valor redigido ou se não
    /// traz cada trecho esperado.
    fn assert_unmatched(&self, marker: &str, expected: &[&str]) {
        assert!(self.is_error, "a chamada não falhou: {self:?}");
        let said = format!("`{marker}` in ");
        assert!(self.content.contains(&said), "{self:?}");
        assert!(self.content.contains("is a redacted value"), "{self:?}");
        assert!(self.content.contains("No edits were made."), "{self:?}");
        for text in expected {
            assert!(self.content.contains(text), "falta {text}: {self:?}");
        }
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
            options
                .with_env(move |name| {
                    variables
                        .iter()
                        .find(|(variable, _)| variable == name)
                        .map(|(_, value)| value.clone())
                })
                .with_env_vars([("GITHUB_TOKEN", PROCESS)])
        })
        .await;
        let settings = json!({ "providers": { "openai": {
            "base_url": server.base_url(),
            "catalog_url": format!("{}/chatgpt", server.base_url()),
        } } });
        fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
        server.always("GET", "/models", openai::listing(&["gpt-5.5"]));
        server.always("GET", "/chatgpt/models", openai::catalog(vec![]));
        env.runtime
            .secrets()
            .set(&"COFRE_TOKEN".parse().unwrap(), VAULT)
            .await
            .unwrap();
        write(
            &env.home().join(".aws/credentials"),
            &format!("[default]\naws_secret_access_key = {AWS_SECRET}\n"),
        );
        let project = Self { server, env };
        project.file(
            ".env",
            &format!("API_TOKEN={FIRST}\nDB_PASSWORD={DB_PASSWORD}\nPORT=3000\n"),
        );
        project.file(".env.local", &format!("API_TOKEN={SECOND}\n"));
        project.file(
            "mise.toml",
            &format!("[env]\nSENTRY_AUTH_TOKEN = \"{SENTRY}\"\n"),
        );
        project
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.env.project().join(relative)
    }

    fn file(&self, relative: &str, content: &str) {
        write(&self.path(relative), content);
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.path(relative)).unwrap()
    }

    fn exists(&self, relative: &str) -> bool {
        self.path(relative).exists()
    }

    /// Roda um turno no Claude em que o modelo chama `edit_file` com `input`.
    async fn edit(&self, input: Value) -> Answer {
        let thread = self.call(CLAUDE, "edit_file", &input).await;
        self.answer(thread, "toolu_1")
    }

    /// Roda um turno no Claude em que o modelo chama a tool `name` com `input`, e devolve a thread.
    async fn call(&self, model: &str, name: &str, input: &Value) -> ThreadId {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", name, input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        self.turn(model).await
    }

    /// Roda um turno no GPT em que o modelo manda `patch` ao `apply_patch`.
    async fn patch(&self, patch: &str) -> Answer {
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
        let thread = self.turn(GPT).await;
        self.answer(thread, "call_1")
    }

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

    fn answer(&self, thread: ThreadId, id: &str) -> Answer {
        let transcript = self.env.other_connection().load_transcript(thread).unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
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

    /// O transcript de todas as threads e todos os requests ao provider, num texto só.
    fn everything_sent(&self, thread: ThreadId) -> String {
        let transcript = self.env.other_connection().load_transcript(thread).unwrap();
        let requests: String = self
            .server
            .requests()
            .iter()
            .map(|request| String::from_utf8_lossy(&request.body).into_owned())
            .collect();
        format!("{transcript:?}{requests}")
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn edit(old: &str, new: &str) -> Value {
    json!({ "old_string": old, "new_string": new })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marker_in_the_old_string_finds_the_snippet_and_the_file_keeps_the_value() {
    let project = Project::new().await;
    let input = json!({ "path": ".env", "edits": [
        edit("API_TOKEN=[redacted:API_TOKEN]\nDB_PASSWORD", "API_TOKEN=[redacted:API_TOKEN]\nDB_PASS"),
    ] });

    let thread = project.call(CLAUDE, "edit_file", &input).await;

    project.answer(thread, "toolu_1").assert_ok();
    assert_eq!(
        project.read(".env"),
        format!("API_TOKEN={FIRST}\nDB_PASS={DB_PASSWORD}\nPORT=3000\n")
    );
    let sent = project.everything_sent(thread);
    for value in [FIRST, DB_PASSWORD] {
        assert!(!sent.contains(value), "{value} vazou: {sent}");
    }
    assert!(sent.contains("API_TOKEN=[redacted:API_TOKEN]"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_marker_of_a_name_is_the_occurrence_of_the_same_order_in_the_file() {
    let project = Project::new().await;
    project.file("config.txt", &format!("um: {FIRST}\ndois: {SECOND}\nfim\n"));

    let answer = project
        .edit(json!({ "path": "config.txt", "edits": [
            edit(
                "um: [redacted:API_TOKEN]\ndois: [redacted:API_TOKEN]\nfim",
                "um: [redacted:API_TOKEN]\ndois: [redacted:API_TOKEN]\nfim de tudo",
            ),
            edit("fim de tudo\n", "fim de tudo\num de novo: [redacted:API_TOKEN]\ndois de novo: [redacted:API_TOKEN]\n"),
        ] }))
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read("config.txt"),
        format!(
            "um: {FIRST}\ndois: {SECOND}\nfim de tudo\num de novo: {FIRST}\ndois de novo: \
             {SECOND}\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marker_only_in_the_new_string_moves_or_copies_the_line_with_the_value() {
    let project = Project::new().await;

    let answer = project
        .edit(json!({ "path": ".env", "edits": [
            edit("DB_PASSWORD=[redacted:DB_PASSWORD]\n", ""),
            edit(
                "PORT=3000\n",
                "PORT=3000\nDB_PASSWORD=[redacted:DB_PASSWORD]\nCOPY=[redacted:API_TOKEN]\n\
                 AGAIN=[redacted:API_TOKEN]\n",
            ),
        ] }))
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read(".env"),
        format!(
            "API_TOKEN={FIRST}\nPORT=3000\nDB_PASSWORD={DB_PASSWORD}\nCOPY={FIRST}\nAGAIN={FIRST}\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn when_every_occurrence_has_the_same_value_any_marker_of_the_name_is_that_value() {
    let project = Project::new().await;
    project.file("config.txt", &format!("a: {FIRST}\nb: {FIRST}\n"));

    let answer = project
        .edit(json!({ "path": "config.txt", "edits": [
            edit("b: [redacted:API_TOKEN]\n", "b: [redacted:API_TOKEN]\nc: [redacted:API_TOKEN] [redacted:API_TOKEN]\n"),
        ] }))
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read("config.txt"),
        format!("a: {FIRST}\nb: {FIRST}\nc: {FIRST} {FIRST}\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_string_must_still_match_once_after_the_markers_turn_into_values() {
    let project = Project::new().await;
    project.file("config.txt", &format!("a: {FIRST}\na: {FIRST}\n"));

    let answer = project
        .edit(json!({ "path": "config.txt", "edits": [
            edit("a: [redacted:API_TOKEN]", "b: [redacted:API_TOKEN]"),
        ] }))
        .await;

    assert!(answer.is_error, "{answer:?}");
    assert!(answer.content.contains("matches 2 places"), "{answer:?}");
    assert_eq!(
        project.read("config.txt"),
        format!("a: {FIRST}\na: {FIRST}\n")
    );
}

/// Um `.env` com o `API_TOKEN` de cada ambiente numa seção.
fn per_environment() -> String {
    format!("# dev\nAPI_TOKEN={FIRST}\n# prod\nAPI_TOKEN={SECOND}\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_of_the_second_occurrence_edits_only_that_line_and_keeps_its_value() {
    let project = Project::new().await;
    project.file(".env", &per_environment());

    let answer = project
        .edit(json!({ "path": ".env", "edits": [
            edit("# prod\nAPI_TOKEN=[redacted:API_TOKEN]\n", "# prod\nAPI_TOKEN=[redacted:API_TOKEN]\nDEBUG=0\n"),
        ] }))
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read(".env"),
        format!("# dev\nAPI_TOKEN={FIRST}\n# prod\nAPI_TOKEN={SECOND}\nDEBUG=0\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_new_string_takes_the_occurrences_the_old_string_chose_in_the_same_order() {
    let project = Project::new().await;
    project.file(".env.prod", &format!("API_TOKEN={THIRD}\n"));
    project.file(
        ".env",
        &format!(
            "# dev\nAPI_TOKEN={FIRST}\n# staging\nAPI_TOKEN={SECOND}\n# prod\nAPI_TOKEN={THIRD}\n"
        ),
    );

    // Os dois últimos blocos trocam de lugar; o terceiro marcador do texto novo sobra.
    let answer = project
        .edit(json!({ "path": ".env", "edits": [
            edit(
                "# staging\nAPI_TOKEN=[redacted:API_TOKEN]\n# prod\nAPI_TOKEN=[redacted:API_TOKEN]\n",
                "# prod\nAPI_TOKEN=[redacted:API_TOKEN]\n# staging\nAPI_TOKEN=[redacted:API_TOKEN]\n\
                 COPY=[redacted:API_TOKEN]\n",
            ),
        ] }))
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read(".env"),
        format!(
            "# dev\nAPI_TOKEN={FIRST}\n# prod\nAPI_TOKEN={SECOND}\n# staging\nAPI_TOKEN={THIRD}\n\
             COPY={THIRD}\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_string_that_matches_at_more_than_one_position_fails_asking_for_context() {
    let project = Project::new().await;
    project.file(".env", &per_environment());

    let answer = project
        .edit(json!({ "path": ".env", "edits": [
            edit("API_TOKEN=[redacted:API_TOKEN]\n", "API_TOKEN=[redacted:API_TOKEN]\nDEBUG=0\n"),
        ] }))
        .await;

    assert!(answer.is_error, "{answer:?}");
    assert!(answer.content.contains("matches 2 places"), "{answer:?}");
    assert!(
        answer.content.contains("more surrounding context"),
        "{answer:?}"
    );
    assert!(answer.content.contains("No edits were made."), "{answer:?}");
    assert_eq!(project.read(".env"), per_environment());
}

#[tokio::test(flavor = "multi_thread")]
async fn markers_with_too_many_positions_fail_the_edit_asking_for_fewer_markers() {
    let project = Project::new().await;
    // 33 tokens de cada tipo, todos diferentes: 33 × 33 posições passam do limite.
    let (aws, github) = (
        ["AKIA", "ABCDEFGHIJ2345"].concat(),
        ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3z"].concat(),
    );
    let text = (0..33).fold(String::new(), |mut text, index| {
        writeln!(text, "aws: {aws}{index:02}\ngh: {github}{index:02}").unwrap();
        text
    });
    project.file("tokens.txt", &text);

    let answer = project
        .edit(json!({ "path": "tokens.txt", "edits": [
            edit("aws: [redacted:aws-key]\ngh: [redacted:github-token]\n", ""),
        ] }))
        .await;

    assert!(answer.is_error, "{answer:?}");
    assert!(
        answer.content.contains("more than 1024 combinations"),
        "{answer:?}"
    );
    assert!(
        answer.content.contains("the `old_string` of edit 1"),
        "{answer:?}"
    );
    assert_eq!(project.read("tokens.txt"), text);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pattern_marker_and_a_marker_the_file_has_as_text_follow_the_same_rule() {
    let project = Project::new().await;
    let text = format!("chave: {}\nexemplo: [redacted]\nfim\n", aws_key());
    project.file("notas.txt", &text);

    let answer = project
        .edit(json!({ "path": "notas.txt", "edits": [
            edit(
                "chave: [redacted:aws-key]\nexemplo: [redacted]\nfim",
                "exemplo: [redacted]\nchave: [redacted:aws-key]\nfim",
            ),
        ] }))
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read("notas.txt"),
        format!("exemplo: [redacted]\nchave: {}\nfim\n", aws_key())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marker_without_match_fails_the_edit_and_writes_nothing() {
    let project = Project::new().await;
    project.file("config.txt", &format!("um: {FIRST}\ndois: {SECOND}\n"));
    let before = project.read("config.txt");

    // Um nome que não está redigido no arquivo.
    let absent = project
        .edit(json!({ "path": "config.txt", "edits": [
            edit("dois", "tres"),
            edit("um: [redacted:DB_PASSWORD]", "um"),
        ] }))
        .await;
    // Um índice além das ocorrências, com valores diferentes.
    let beyond = project
        .edit(json!({ "path": "config.txt", "edits": [
            edit("dois", "tres: [redacted:API_TOKEN] [redacted:API_TOKEN] [redacted:API_TOKEN]"),
        ] }))
        .await;
    // Um arquivo novo.
    let created = project
        .edit(json!({ "path": "novo.txt", "edits": [
            edit("", "token: [redacted:API_TOKEN]\n"),
        ] }))
        .await;

    absent.assert_unmatched("[redacted:DB_PASSWORD]", &["the `old_string` of edit 2"]);
    beyond.assert_unmatched("[redacted:API_TOKEN]", &["the `new_string` of edit 1"]);
    created.assert_unmatched("[redacted:API_TOKEN]", &["the `new_string` of edit 1"]);
    assert_eq!(project.read("config.txt"), before);
    assert!(!project.exists("novo.txt"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_patch_restores_the_old_side_and_numbers_the_new_side_over_context_and_added_lines() {
    let project = Project::new().await;
    project.file(
        "config.txt",
        &format!("topo\num: {FIRST}\ndois: {SECOND}\nfim\n"),
    );

    // O lado novo é ` um:`, `+dois: trocado` e `+dois de novo:`: o contexto conta como o primeiro
    // marcador dele, e o acrescentado é o segundo.
    let answer = project
        .patch(
            "*** Begin Patch\n*** Update File: config.txt\n@@ topo\n um: [redacted:API_TOKEN]\n\
             -dois: [redacted:API_TOKEN]\n+dois: trocado\n+dois de novo: [redacted:API_TOKEN]\n fim\n\
             *** End Patch",
        )
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read("config.txt"),
        format!("topo\num: {FIRST}\ndois: trocado\ndois de novo: {SECOND}\nfim\n")
    );
}

/// Copiar a linha de um `API_TOKEN` grava o mesmo valor pelo `edit_file` e pelo `apply_patch`
/// (J55): o lado novo numera os marcadores sobre o texto novo inteiro, com a linha mantida.
#[tokio::test(flavor = "multi_thread")]
async fn copying_a_line_with_a_marker_writes_the_same_value_in_both_tools() {
    let original = format!("A=1\nAPI_TOKEN={FIRST}\nB=2\nAPI_TOKEN={SECOND}\n");
    let expected = format!("A=1\nAPI_TOKEN={FIRST}\nCOPY={SECOND}\nB=2\nAPI_TOKEN={SECOND}\n");
    let edited = Project::new().await;
    edited.file("config.txt", &original);
    let patched = Project::new().await;
    patched.file("config.txt", &original);

    let by_edit = edited
        .edit(json!({ "path": "config.txt", "edits": [edit(
            "A=1\nAPI_TOKEN=[redacted:API_TOKEN]\n",
            "A=1\nAPI_TOKEN=[redacted:API_TOKEN]\nCOPY=[redacted:API_TOKEN]\n",
        )] }))
        .await;
    let by_patch = patched
        .patch(
            "*** Begin Patch\n*** Update File: config.txt\n A=1\n API_TOKEN=[redacted:API_TOKEN]\n\
             +COPY=[redacted:API_TOKEN]\n*** End Patch",
        )
        .await;

    by_edit.assert_ok();
    by_patch.assert_ok();
    assert_eq!(edited.read("config.txt"), expected);
    assert_eq!(patched.read("config.txt"), expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_chunk_of_a_patch_finds_the_occurrence_its_context_points_to() {
    let project = Project::new().await;
    project.file(".env", &per_environment());

    let answer = project
        .patch(
            "*** Begin Patch\n*** Update File: .env\n # dev\n-API_TOKEN=[redacted:API_TOKEN]\n\
             +API_TOKEN=[redacted:API_TOKEN] # dev\n@@ # prod\n-API_TOKEN=[redacted:API_TOKEN]\n\
             +API_TOKEN=[redacted:API_TOKEN] # prod\n+DEBUG=0\n*** End Patch",
        )
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read(".env"),
        format!("# dev\nAPI_TOKEN={FIRST} # dev\n# prod\nAPI_TOKEN={SECOND} # prod\nDEBUG=0\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_that_matches_at_more_than_one_position_changes_no_file() {
    let project = Project::new().await;
    project.file(".env", &per_environment());

    let answer = project
        .patch(
            "*** Begin Patch\n*** Update File: .env\n-API_TOKEN=[redacted:API_TOKEN]\n\
             +API_TOKEN=[redacted:API_TOKEN] # x\n*** End Patch",
        )
        .await;

    assert!(answer.is_error, "{answer:?}");
    assert!(answer.content.contains("matches 2 places"), "{answer:?}");
    assert_eq!(project.read(".env"), per_environment());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_patch_with_a_marker_without_match_changes_no_file() {
    let project = Project::new().await;
    project.file("a.txt", "a\n");
    project.file("b.txt", &format!("b: {FIRST}\n"));

    let updated = project
        .patch(
            "*** Begin Patch\n*** Update File: a.txt\n-a\n+aa\n*** Update File: b.txt\n\
             -b: [redacted:API_TOKEN]\n+b: [redacted:API_TOKEN] [redacted:DB_PASSWORD]\n\
             *** End Patch",
        )
        .await;
    let added = project
        .patch(
            "*** Begin Patch\n*** Update File: a.txt\n-a\n+aa\n*** Add File: novo.txt\n\
             +token: [redacted:API_TOKEN]\n*** End Patch",
        )
        .await;

    updated.assert_unmatched("[redacted:DB_PASSWORD]", &["chunk 1 of `b.txt`"]);
    added.assert_unmatched("[redacted:API_TOKEN]", &["`*** Add File: novo.txt`"]);
    assert_eq!(project.read("a.txt"), "a\n");
    assert_eq!(project.read("b.txt"), format!("b: {FIRST}\n"));
    assert!(!project.exists("novo.txt"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_error_says_how_a_command_gets_the_value_from_each_origin() {
    let project = Project::new().await;
    let home = project.env.home();
    let dir = fs::canonicalize(project.env.project()).unwrap();
    let cases = [
        (
            "[redacted:DB_PASSWORD]",
            vec![
                format!("comes from `{}`", dir.join(".env").display()),
                "source".to_owned(),
            ],
        ),
        (
            "[redacted:SENTRY_AUTH_TOKEN]",
            vec![
                format!("`{}`", dir.join("mise.toml").display()),
                "mise exec".to_owned(),
            ],
        ),
        (
            "[redacted:aws_secret_access_key]",
            vec![
                format!("comes from `{}`", home.join(".aws/credentials").display()),
                "the CLI that reads that file".to_owned(),
            ],
        ),
        (
            "[redacted:COFRE_TOKEN]",
            vec![
                "secret of the Trama vault".to_owned(),
                "not in the terminal".to_owned(),
            ],
        ),
        (
            "[redacted:GITHUB_TOKEN]",
            vec!["`$GITHUB_TOKEN`".to_owned()],
        ),
        (
            "[redacted:ANTHROPIC_API_KEY]",
            vec![
                "credential of a model provider".to_owned(),
                "does not reach the terminal".to_owned(),
                "ask the person to provide it".to_owned(),
            ],
        ),
        (
            "[redacted:aws-key]",
            vec!["A token pattern redacted it, and its origin is unknown.".to_owned()],
        ),
        (
            "[redacted:NAO_EXISTE]",
            vec!["Its origin is unknown.".to_owned()],
        ),
    ];

    for (marker, expected) in cases {
        let answer = project
            .edit(json!({ "path": "novo.txt", "edits": [edit("", &format!("x: {marker}\n"))] }))
            .await;

        let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
        answer.assert_unmatched(marker, &expected);
    }
    assert!(!project.exists("novo.txt"));
}

/// Um processo que já rodou um turno noutro checkout redige com os `.env*` dos dois (J54), e o erro
/// de um marcador aponta o arquivo do checkout do turno, que também tem o nome.
#[tokio::test(flavor = "multi_thread")]
async fn the_error_points_to_the_file_of_the_turn_checkout_over_another_checkout_seen() {
    let project = Project::new().await;
    let other = project.env.dir.path().join("outro");
    write(&other.join(".env"), "API_TOKEN=valor-do-outro-checkout\n");
    let opened = project.env.runtime.open_workspace(&other).await.unwrap();
    project.server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let handle = project
        .env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(CLAUDE.parse().unwrap()),
        )
        .await
        .unwrap();
    finish(handle).await;

    let answer = project
        .edit(json!({ "path": "novo.txt", "edits": [edit("", "x: [redacted:API_TOKEN]\n")] }))
        .await;

    let dir = fs::canonicalize(project.env.project()).unwrap();
    let local = dir.join(".env.local").display().to_string();
    answer.assert_unmatched("[redacted:API_TOKEN]", &[&format!("comes from `{local}`")]);
    assert!(!answer.content.contains("outro"), "{answer:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_runs_the_command_with_the_marker_as_literal_text() {
    let project = Project::new().await;
    let input = json!({ "command": "printf '%s' '[redacted:API_TOKEN]' > saida.txt" });

    let thread = project.call(CLAUDE, "terminal", &input).await;

    project.answer(thread, "toolu_1").assert_ok();
    assert_eq!(project.read("saida.txt"), "[redacted:API_TOKEN]");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mcp_server_gets_the_marker_as_literal_text_in_the_arguments() {
    let project = Project::new().await;
    let schema = json!({
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "type": "object",
    });
    let fake = FakeServer::new().tool("echo", "Echoes the text.", schema);
    let mut settings: Value = serde_json::from_str(
        &fs::read_to_string(project.env.runtime.instance().settings()).unwrap(),
    )
    .unwrap();
    settings["mcp"] = json!({ "servers": { "fake": fake.entry() } });
    instance_settings(&project.env.instance(), &settings);
    let input = json!({ "tool_id": "fake__echo", "arguments": { "text": "[redacted:API_TOKEN]" } });

    project.call(CLAUDE, "invoke_mcp_tool", &input).await;

    assert_eq!(
        fake.calls(),
        [json!({ "name": "echo", "arguments": { "text": "[redacted:API_TOKEN]" } })]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marker_of_a_value_with_line_breaks_keeps_its_lines_in_the_patch() {
    let project = Project::new().await;
    let key = [
        "-----BEGIN ",
        "OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk=\n-----END ",
        "OPENSSH PRIVATE KEY-----",
    ]
    .concat();
    project.file("chave.txt", &format!("antes\n{key}\ndepois\n"));

    let answer = project
        .patch(
            "*** Begin Patch\n*** Update File: chave.txt\n antes\n [redacted:private-key]\n\
             -depois\n+copia:\n+[redacted:private-key]\n*** End Patch",
        )
        .await;

    answer.assert_ok();
    assert_eq!(
        project.read("chave.txt"),
        format!("antes\n{key}\ncopia:\n{key}\n")
    );
}
