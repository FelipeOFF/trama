//! As tools de leitura pela API do runtime: o modelo pede a tool num turno, e o teste lê o
//! resultado que o request seguinte leva de volta a ele.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

use common::anthropic::{message_end, message_start, text_block};
use common::fifo::Fifo;
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, TurnState};

/// Um projeto com arquivos e um modelo roteirizado que chama uma tool por turno.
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
    fn ok(content: &str) -> Self {
        Self {
            content: content.to_owned(),
            is_error: false,
        }
    }

    /// Falha se a chamada não falhou ou se o motivo não cita `expected`.
    fn assert_error_mentions(&self, expected: &str) {
        assert!(self.is_error, "a chamada não falhou: {self:?}");
        assert!(self.content.contains(expected), "{self:?}");
    }
}

impl Project {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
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

    /// Roda um turno em que o modelo chama `name` com `input`, e devolve o resultado.
    async fn call(&self, name: &str, input: Value) -> Answer {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", name, &input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (_, outcome) = finish(self.env.start("Use a tool").await).await;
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
async fn read_file_reads_the_requested_line_range() {
    let project = Project::new().await;
    project.file("src/letras.txt", "a\nb\nc\nd\ne\n");

    let middle = project
        .call(
            "read_file",
            json!({ "path": "src/letras.txt", "start_line": 2, "end_line": 4 }),
        )
        .await;
    let tail = project
        .call(
            "read_file",
            json!({ "path": "src/letras.txt", "start_line": 4 }),
        )
        .await;
    let head = project
        .call(
            "read_file",
            json!({ "path": "src/letras.txt", "end_line": 2 }),
        )
        .await;

    assert_eq!(middle, Answer::ok("     2\tb\n     3\tc\n     4\td\n"));
    assert_eq!(tail, Answer::ok("     4\td\n     5\te\n"));
    assert_eq!(head, Answer::ok("     1\ta\n     2\tb\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn read_file_explains_what_it_cannot_read() {
    let project = Project::new().await;
    project.file("src/letras.txt", "a\nb\n");

    let missing = project
        .call("read_file", json!({ "path": "src/nada.txt" }))
        .await;
    let directory = project.call("read_file", json!({ "path": "src" })).await;
    let past_the_end = project
        .call(
            "read_file",
            json!({ "path": "src/letras.txt", "start_line": 3 }),
        )
        .await;
    let backwards = project
        .call(
            "read_file",
            json!({ "path": "src/letras.txt", "start_line": 2, "end_line": 1 }),
        )
        .await;
    let without_path = project.call("read_file", json!({})).await;

    missing.assert_error_mentions("does not exist");
    directory.assert_error_mentions("list_directory");
    past_the_end.assert_error_mentions("2 lines");
    backwards.assert_error_mentions("end_line");
    without_path.assert_error_mentions("path");
}

#[tokio::test(flavor = "multi_thread")]
async fn read_file_says_when_the_file_is_empty() {
    let project = Project::new().await;
    project.file("vazio.txt", "");

    let empty = project
        .call("read_file", json!({ "path": "vazio.txt" }))
        .await;

    assert_eq!(empty, Answer::ok("`vazio.txt` is empty."));
}

#[tokio::test(flavor = "multi_thread")]
async fn list_directory_lists_the_immediate_children_from_the_checkout_root() {
    let project = Project::new().await;
    project.file("src/lib.rs", "");
    project.file("src/tools/grep.rs", "");
    project.file("src/.env.example", "");
    fs::create_dir(project.path("src/vazia")).unwrap();

    let listed = project
        .call("list_directory", json!({ "path": "src" }))
        .await;
    let empty = project
        .call("list_directory", json!({ "path": "src/vazia" }))
        .await;
    let file = project
        .call("list_directory", json!({ "path": "src/lib.rs" }))
        .await;
    let root = project.call("list_directory", json!({})).await;

    assert_eq!(
        listed,
        Answer::ok("src/.env.example\nsrc/lib.rs\nsrc/tools/\nsrc/vazia/\n")
    );
    assert_eq!(empty, Answer::ok("`src/vazia` is empty."));
    file.assert_error_mentions("read_file");
    assert!(root.content.lines().any(|line| line == "src/"), "{root:?}");
}

/// Um projeto com código para as buscas.
async fn searchable() -> Project {
    let project = Project::new().await;
    project.file(
        "src/main.rs",
        "fn main() {\n    let total = soma(1, 2);\n}\n",
    );
    project.file(
        "src/conta.rs",
        "// Soma dois números.\nfn soma(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    );
    project.file("docs/notas.md", "A função soma(a, b) devolve a + b.\n");
    project
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_lists_each_matching_line_with_its_path_and_number() {
    let project = searchable().await;

    let found = project
        .call("grep", json!({ "pattern": r"soma\([a-z]" }))
        .await;
    let nothing = project.call("grep", json!({ "pattern": "subtrai" })).await;
    let invalid = project.call("grep", json!({ "pattern": "soma(" })).await;

    assert_eq!(
        found,
        Answer::ok(
            "## docs/notas.md:1\n\
             1:A função soma(a, b) devolve a + b.\n\
             \n\
             ## src/conta.rs:2 › fn soma\n\
             2:fn soma(a: i32, b: i32) -> i32 {\n\
             3-    a + b\n\
             4-}\n"
        )
    );
    assert_eq!(nothing, Answer::ok("No matches for `subtrai`."));
    invalid.assert_error_mentions("regex");
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_narrows_the_search_by_path_and_globs() {
    let project = searchable().await;

    let in_src = project
        .call("grep", json!({ "pattern": "soma", "path": "src" }))
        .await;
    let one_file = project
        .call("grep", json!({ "pattern": "soma", "path": "src/main.rs" }))
        .await;
    let markdown = project
        .call("grep", json!({ "pattern": "soma", "globs": ["*.md"] }))
        .await;
    let not_markdown = project
        .call(
            "grep",
            json!({ "pattern": "soma", "globs": ["!*.md"], "output_mode": "files" }),
        )
        .await;

    let in_main = "## src/main.rs:2 › fn main\n\
                   1-fn main() {\n\
                   2:    let total = soma(1, 2);\n\
                   3-}\n";
    assert_eq!(
        in_src,
        Answer::ok(
            &("## src/conta.rs:2 › fn soma\n\
               2:fn soma(a: i32, b: i32) -> i32 {\n\
               3-    a + b\n\
               4-}\n\
               \n"
            .to_owned()
                + in_main)
        )
    );
    assert_eq!(one_file, Answer::ok(in_main));
    assert_eq!(
        markdown,
        Answer::ok("## docs/notas.md:1\n1:A função soma(a, b) devolve a + b.\n")
    );
    assert_eq!(not_markdown, Answer::ok("src/conta.rs\nsrc/main.rs\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_matches_case_and_literal_text_as_asked() {
    let project = searchable().await;

    let sensitive = project
        .call("grep", json!({ "pattern": "Soma", "output_mode": "files" }))
        .await;
    let insensitive = project
        .call(
            "grep",
            json!({ "pattern": "Soma", "case_sensitive": false, "output_mode": "files" }),
        )
        .await;
    let literal = project
        .call("grep", json!({ "pattern": "a + b", "literal": true }))
        .await;

    assert_eq!(sensitive, Answer::ok("src/conta.rs\n"));
    assert_eq!(
        insensitive,
        Answer::ok("docs/notas.md\nsrc/conta.rs\nsrc/main.rs\n")
    );
    assert_eq!(
        literal,
        Answer::ok(
            "## docs/notas.md:1\n\
             1:A função soma(a, b) devolve a + b.\n\
             \n\
             ## src/conta.rs:3 › fn soma\n\
             2-fn soma(a: i32, b: i32) -> i32 {\n\
             3:    a + b\n\
             4-}\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_stops_at_50_matches_by_default_and_never_shows_more_than_200() {
    let project = Project::new().await;
    let lines = (1..=250).fold(String::new(), |mut lines, line| {
        let _ = writeln!(lines, "linha {line}");
        lines
    });
    project.file("muitas.txt", &lines);
    let shown = |count: usize| {
        (1..=count).fold(String::new(), |mut shown, line| {
            let _ = writeln!(shown, "muitas.txt:{line}:linha {line}");
            shown
        })
    };

    let default = project.call("grep", json!({ "pattern": "linha" })).await;
    let few = project
        .call("grep", json!({ "pattern": "linha", "max_matches": 3 }))
        .await;
    let too_many = project
        .call("grep", json!({ "pattern": "linha", "max_matches": 1000 }))
        .await;

    assert_eq!(
        default.content,
        shown(50)
            + "\nShowing the first 50 matches; there are more. Narrow the search, or raise \
                     max_matches (up to 200).\n"
    );
    assert_eq!(
        few.content,
        shown(3)
            + "\nShowing the first 3 matches; there are more. Narrow the search, or raise \
                    max_matches (up to 200).\n"
    );
    assert_eq!(
        too_many.content,
        shown(200)
            + "\nShowing the first 200 matches; there are more. Narrow the search, or \
                      raise max_matches (up to 200).\n"
    );
}

/// Um arquivo Rust maior que uma página: uma struct, um impl com dois métodos, o segundo com 500
/// linhas de comentário, e uma função de uma linha só.
fn large_rust() -> String {
    let mut text =
        "//! Contas grandes.\n\npub struct Conta {\n    saldo: i64,\n}\n\nimpl Conta {\n    \
                    pub fn nova() -> Self {\n        Self { saldo: 0 }\n    }\n\n    \
                    pub fn soma(&mut self, valor: i64) {\n"
            .to_owned();
    for line in 1..=500 {
        let _ = writeln!(text, "        // linha de preenchimento {line}");
    }
    text + "        self.saldo += valor;\n    }\n}\n\nfn main() {}\n"
}

#[tokio::test(flavor = "multi_thread")]
async fn read_file_returns_the_outline_of_a_large_file_with_symbols() {
    let project = Project::new().await;
    project.file("src/grande.rs", &large_rust());

    let outline = project
        .call("read_file", json!({ "path": "src/grande.rs" }))
        .await;
    let range = project
        .call(
            "read_file",
            json!({ "path": "src/grande.rs", "start_line": 512, "end_line": 515 }),
        )
        .await;

    assert_eq!(
        outline,
        Answer::ok(
            "`src/grande.rs` is too large to read at once, so this is its outline, with the \
             lines of each symbol. Read the lines you need with start_line and end_line.\n\n\
             struct Conta (lines 3-5)\n\
             impl Conta (lines 7-515)\n\
             \x20 fn nova (lines 8-10)\n\
             \x20 fn soma (lines 12-514)\n\
             fn main (line 517)\n"
        )
    );
    assert_eq!(
        range,
        Answer::ok(
            "   512\t        // linha de preenchimento 500\n\
             \x20  513\t        self.saldo += valor;\n\
             \x20  514\t    }\n\
             \x20  515\t}\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn outlines_and_grep_keep_real_symbols_after_multiline_strings() {
    let project = Project::new().await;
    let source = "fn before() {\n    let text = \"a\\\nb\";\n    let sample = r#\"\nfn phantom() {}\n\"#;\n}\nfn after() {\n    target();\n}\n";
    project.file(
        "src/strings.rs",
        &(source.to_owned() + &"// padding to make the source larger than one page\n".repeat(500)),
    );

    let outline = project
        .call("read_file", json!({ "path": "src/strings.rs" }))
        .await;
    assert!(!outline.is_error);
    assert!(
        outline
            .content
            .ends_with("fn before (lines 1-7)\nfn after (lines 8-10)\n"),
        "{outline:?}"
    );
    assert!(!outline.content.contains("phantom"));
    let found = project
        .call(
            "grep",
            json!({ "pattern": "target", "path": "src/strings.rs" }),
        )
        .await;
    assert_eq!(
        found,
        Answer::ok("## src/strings.rs:9 › fn after\n8-fn after() {\n9:    target();\n10-}\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn outlines_and_grep_keep_typescript_bodies_with_return_types_and_regexes() {
    let project = Project::new().await;
    let source = "function make(): { value: number } {\n  return { value: 1 };\n}\nexport const load = (\n id: number,\n) => {\n  const pattern = /}/;\n  return make();\n};\n";
    project.file(
        "src/typed.ts",
        &(source.to_owned() + &"// padding to make the source larger than one page\n".repeat(500)),
    );

    let outline = project
        .call("read_file", json!({ "path": "src/typed.ts" }))
        .await;
    assert!(!outline.is_error);
    assert!(
        outline
            .content
            .ends_with("function make (lines 1-3)\nconst load (lines 4-9)\n"),
        "{outline:?}"
    );
    let found = project
        .call(
            "grep",
            json!({ "pattern": "return make", "path": "src/typed.ts" }),
        )
        .await;
    assert_eq!(
        found,
        Answer::ok(
            "## src/typed.ts:8 › const load\n4-export const load = (\n5- id: number,\n6-) => {\n7-  const pattern = /}/;\n8:  return make();\n9-};\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_expands_a_match_deep_in_a_symbol_to_its_head_and_neighbours() {
    let project = Project::new().await;
    project.file("src/grande.rs", &large_rust());

    let found = project
        .call("grep", json!({ "pattern": r"saldo \+= valor" }))
        .await;

    assert_eq!(
        found,
        Answer::ok(
            "## src/grande.rs:513 › impl Conta › fn soma\n\
             12-    pub fn soma(&mut self, valor: i64) {\n\
             13-        // linha de preenchimento 1\n\
             14-        // linha de preenchimento 2\n\
             …\n\
             511-        // linha de preenchimento 499\n\
             512-        // linha de preenchimento 500\n\
             513:        self.saldo += valor;\n\
             514-    }\n\
             (496 more lines in `fn soma`; read the file to see the rest)\n"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_expands_up_to_5_matches_and_lists_more_as_lines() {
    let project = Project::new().await;
    project.file("lista.txt", "a1\na2\na3\na4\na5\na6\n");

    let five = project.call("grep", json!({ "pattern": "a[1-5]" })).await;
    let six = project.call("grep", json!({ "pattern": "a[1-6]" })).await;
    let narrowed = project
        .call("grep", json!({ "pattern": "a[1-5]", "max_matches": 4 }))
        .await;

    assert!(
        five.content
            .starts_with("## lista.txt:1\n1:a1\n2-a2\n3-a3\n\n## lista.txt:2\n"),
        "{five:?}"
    );
    assert_eq!(five.content.matches("## lista.txt:").count(), 5);
    assert!(
        five.content
            .ends_with("## lista.txt:5\n3-a3\n4-a4\n5:a5\n6-a6\n"),
        "{five:?}"
    );
    assert_eq!(
        six,
        Answer::ok(
            "lista.txt:1:a1\nlista.txt:2:a2\nlista.txt:3:a3\nlista.txt:4:a4\nlista.txt:5:a5\n\
             lista.txt:6:a6\n"
        )
    );
    assert!(
        narrowed.content.starts_with("lista.txt:1:a1\n"),
        "{narrowed:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_skips_ignored_files_and_the_vcs_folders() {
    let project = searchable().await;
    project.file(".gitignore", "target/\n");
    project.file("target/gerado.rs", "fn soma() {}\n");
    project.file(".git/HEAD", "soma\n");
    project.file(".github/notas.md", "soma\n");

    let found = project
        .call("grep", json!({ "pattern": "soma", "output_mode": "files" }))
        .await;

    assert_eq!(
        found,
        Answer::ok(".github/notas.md\ndocs/notas.md\nsrc/conta.rs\nsrc/main.rs\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tools_refuse_paths_that_leave_the_checkout() {
    let project = Project::new().await;
    let outside = project.env.dir.path().join("fora");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("segredo.txt"), "segredo\n").unwrap();
    std::os::unix::fs::symlink(&outside, project.path("atalho")).unwrap();
    std::os::unix::fs::symlink(outside.join("segredo.txt"), project.path("segredo.txt")).unwrap();
    project.file("a.txt", "a\n");
    std::os::unix::fs::symlink(project.path("a.txt"), project.path("dentro.txt")).unwrap();

    let through_folder = project
        .call("read_file", json!({ "path": "atalho/segredo.txt" }))
        .await;
    let file_link = project
        .call("read_file", json!({ "path": "segredo.txt" }))
        .await;
    let listed = project
        .call("list_directory", json!({ "path": "atalho" }))
        .await;
    let searched = project
        .call("grep", json!({ "pattern": "segredo", "path": "atalho" }))
        .await;
    let parent = project
        .call("read_file", json!({ "path": "../fora/segredo.txt" }))
        .await;
    let absolute = project
        .call(
            "read_file",
            json!({ "path": outside.join("segredo.txt").to_str().unwrap() }),
        )
        .await;
    let link_inside = project
        .call("read_file", json!({ "path": "dentro.txt" }))
        .await;
    let whole_checkout = project.call("grep", json!({ "pattern": "segredo" })).await;

    through_folder.assert_error_mentions("symlink that leaves the checkout");
    file_link.assert_error_mentions("symlink that leaves the checkout");
    listed.assert_error_mentions("symlink that leaves the checkout");
    searched.assert_error_mentions("symlink that leaves the checkout");
    parent.assert_error_mentions("outside the checkout");
    absolute.assert_error_mentions("outside the checkout");
    assert_eq!(link_inside, Answer::ok("     1\ta\n"));
    assert_eq!(whole_checkout, Answer::ok("No matches for `segredo`."));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_does_not_exist_answers_the_model_with_an_error() {
    let project = Project::new().await;

    let missing = project.call("apaga_tudo", json!({})).await;

    assert_eq!(
        missing,
        Answer {
            content: "There is no tool named `apaga_tudo`.".to_owned(),
            is_error: true,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn special_files_cannot_hold_a_read_or_a_search_open() {
    let project = Project::new().await;
    project.file("a.txt", "needle\n");
    let _pipe = Fifo::new(project.path("pipe"));

    let read = project.call("read_file", json!({ "path": "pipe" })).await;
    read.assert_error_mentions("regular files");
    let listed = project
        .call("list_directory", json!({ "path": "pipe" }))
        .await;
    listed.assert_error_mentions("read_file");

    let _ignore = Fifo::new(project.path(".gitignore"));
    let searched = project.call("grep", json!({ "pattern": "needle" })).await;
    assert_eq!(searched, Answer::ok("## a.txt:1\n1:needle\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_applies_nested_ignores_and_explicit_globs_in_precedence_order() {
    let project = Project::new().await;
    project.file(".gitignore", "ignored/\n*.tmp\n");
    project.file("ignored/hidden.rs", "needle\n");
    project.file("src/.gitignore", "*.rs\n!keep.rs\n[\n");
    project.file("src/a.rs", "needle\n");
    project.file("src/keep.rs", "needle\n");
    project.file("src/file.tmp", "needle\n");
    project.file("src/deep/.gitignore", "!deep.rs\n");
    project.file("src/deep/deep.rs", "needle\n");
    project.file(".jj/store", "needle\n");

    let searched = project
        .call(
            "grep",
            json!({
                "pattern": "needle", "path": "src", "output_mode": "files"
            }),
        )
        .await;
    assert_eq!(searched, Answer::ok("src/deep/deep.rs\nsrc/keep.rs\n"));

    let explicit = project
        .call(
            "grep",
            json!({
                "pattern": "needle", "globs": ["*.rs"], "output_mode": "files"
            }),
        )
        .await;
    assert_eq!(
        explicit,
        Answer::ok("src/a.rs\nsrc/deep/deep.rs\nsrc/keep.rs\n")
    );

    let invalid = project
        .call("grep", json!({ "pattern": "needle", "globs": ["["] }))
        .await;
    invalid.assert_error_mentions("not a valid glob");
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_keeps_checkout_ignores_across_nested_repositories() {
    let project = Project::new().await;
    project.file(".gitignore", "*.tmp\n");
    project.file("root.tmp", "needle\n");
    project.file("vendor/.git", "gitdir: elsewhere\n");
    project.file("vendor/.gitignore", "\u{feff}hidden.rs\n");
    project.file("vendor/hidden.rs", "needle\n");
    project.file("vendor/parent.tmp", "needle\n");
    project.file("vendor/shown.rs", "needle\n");

    let found = project
        .call(
            "grep",
            json!({ "pattern": "needle", "output_mode": "files" }),
        )
        .await;
    assert_eq!(found, Answer::ok("vendor/shown.rs\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn grep_only_loads_linked_ignore_rules_when_they_stay_inside_the_checkout() {
    let project = Project::new().await;
    project.file("a.txt", "needle\n");
    let outside = project.env.dir.path().join("outside-ignore");
    fs::write(&outside, "*.txt\n").unwrap();
    std::os::unix::fs::symlink(&outside, project.path(".gitignore")).unwrap();

    let external = project.call("grep", json!({ "pattern": "needle" })).await;
    assert_eq!(external, Answer::ok("## a.txt:1\n1:needle\n"));

    fs::remove_file(project.path(".gitignore")).unwrap();
    project.file("rules", "*.txt\n");
    std::os::unix::fs::symlink(project.path("rules"), project.path(".gitignore")).unwrap();
    let internal = project.call("grep", json!({ "pattern": "needle" })).await;
    assert_eq!(internal, Answer::ok("No matches for `needle`."));
}
