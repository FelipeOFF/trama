//! Os arquivos de instrução aninhados pela API do runtime (H16, H34): as tools que leem ou editam
//! anexam o `AGENT.md` ou o `AGENTS.md` das pastas tocadas, e uma instrução do projeto só entra
//! quando o arquivo real fica dentro do repositório ou do checkout onde foi achada.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, ThreadId};

struct Project {
    server: TestServer,
    env: Env,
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

    fn file(&self, relative: &str, content: &str) {
        write(&self.path(relative), content);
    }

    /// Roda um turno em que o modelo chama uma tool por rodada, com estes nomes e inputs, e
    /// devolve a thread.
    async fn calls(&self, calls: &[(&str, Value)]) -> ThreadId {
        for (number, (name, input)) in calls.iter().enumerate() {
            self.server.reply(Reply::sse(
                message_start(&format!("msg_{number}"), 10)
                    + &tool_use_block(0, &format!("toolu_{number}"), name, input)
                    + &message_end("tool_use", 5),
            ));
        }
        self.server.reply(Reply::sse(
            message_start("msg_fim", 10)
                + &text_block(0, &["Pronto."])
                + &message_end("end_turn", 1),
        ));
        let (_, outcome) = finish(self.env.start("Trabalhe").await).await;
        outcome.turn.thread_id
    }

    /// Os resultados das chamadas da thread, na ordem.
    fn results(&self, thread: ThreadId) -> Vec<String> {
        let transcript = self.env.other_connection().load_transcript(thread).unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect()
    }

    /// O `system` do primeiro request.
    fn system(&self) -> String {
        self.server.requests()[0].json()["system"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// O bloco anexado com estes arquivos, cada um com o caminho e o texto.
fn nested(files: &[(&str, &str)]) -> String {
    let mut block = "<nested-instructions>\nThese instruction files apply to the folders this \
                     call touched, outermost first. A more specific file overrides a broader \
                     one, and the person's explicit requests override both. Check what you \
                     already changed against them.\n"
        .to_owned();
    for (path, text) in files {
        write!(
            block,
            "\n<instructions path=\"{path}\">\n{text}\n</instructions>\n"
        )
        .unwrap();
    }
    block + "</nested-instructions>"
}

#[tokio::test(flavor = "multi_thread")]
async fn read_file_attaches_the_nested_files_of_the_folder_and_its_parents_once_per_turn() {
    let project = Project::new().await;
    project.file("AGENTS.md", "Regras da raiz.");
    project.file("src/AGENTS.md", "Regras do src.");
    project.file("src/app/AGENT.md", "Regras do app.");
    project.file("src/app/AGENTS.md", "Fica de fora: o AGENT.md vem antes.");
    project.file("src/app/main.rs", "fn main() {}\n");
    project.file("src/app/lib.rs", "pub fn f() {}\n");
    project.file("docs/vazia/AGENTS.md", "  \n");
    project.file("docs/vazia/nota.md", "nota\n");
    fs::create_dir_all(project.path("web/.git")).unwrap();
    project.file("web/.rules", "Regras do web.");
    project.file(
        "web/AGENTS.md",
        "Fica de fora: o .rules do repositório vem antes.",
    );
    project.file("web/index.js", "oi\n");

    let thread = project
        .calls(&[
            ("read_file", json!({ "path": "src/app/main.rs" })),
            ("read_file", json!({ "path": "src/app/lib.rs" })),
            ("read_file", json!({ "path": "docs/vazia/nota.md" })),
            ("read_file", json!({ "path": "web/index.js" })),
        ])
        .await;

    let results = project.results(thread);
    assert_eq!(
        results[0],
        format!(
            "     1\tfn main() {{}}\n\n\n{}",
            nested(&[
                ("src/AGENTS.md", "Regras do src."),
                ("src/app/AGENT.md", "Regras do app."),
            ])
        )
    );
    assert_eq!(results[1], "     1\tpub fn f() {}\n");
    assert_eq!(results[2], "     1\tnota\n");
    assert_eq!(results[3], "     1\toi\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_edit_tools_attach_the_nested_files_of_the_folders_they_change() {
    let project = Project::new().await;
    project.file("pkg/AGENTS.md", "Regras do pkg.");
    project.file("lib/AGENTS.md", "Regras do lib.");
    project.file("lib/a.rs", "a\n");

    let thread = project
        .calls(&[
            (
                "edit_file",
                json!({ "path": "pkg/novo.rs", "edits": [
                    { "old_string": "", "new_string": "novo\n" },
                ] }),
            ),
            (
                "edit_file",
                json!({ "path": "lib/a.rs", "edits": [
                    { "old_string": "a", "new_string": "b" },
                ] }),
            ),
        ])
        .await;

    let results = project.results(thread);
    assert_eq!(
        results[0],
        format!(
            "Created `pkg/novo.rs`.\n\n{}",
            nested(&[("pkg/AGENTS.md", "Regras do pkg.")])
        )
    );
    assert_eq!(
        results[1],
        format!(
            "Edited `lib/a.rs` with 1 edits.\n\n{}",
            nested(&[("lib/AGENTS.md", "Regras do lib.")])
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_instruction_only_counts_when_its_real_file_is_inside_where_it_was_found() {
    let project = Project::new().await;
    let outside = project.env.dir.path().join("fora");
    write(&outside.join("segredo.md"), "Segredo de fora.");
    write(&outside.join("pessoal.md"), "Regra pessoal de outra pasta.");
    symlink(
        outside.join("pessoal.md"),
        project.env.home().join("AGENTS.md"),
    )
    .unwrap();
    symlink(outside.join("segredo.md"), project.path("AGENTS.md")).unwrap();
    project.file("CLAUDE.md", "Regras reais da raiz.");
    fs::create_dir_all(project.path("api/.git")).unwrap();
    project.file(
        "compartilhado.md",
        "Fica de fora: está fora do repositório api.",
    );
    symlink(project.path("compartilhado.md"), project.path("api/.rules")).unwrap();
    project.file("api/docs/regras.md", "Regras do api.");
    symlink(
        project.path("api/docs/regras.md"),
        project.path("api/AGENTS.md"),
    )
    .unwrap();
    project.file("src/AGENTS.md", "Regras reais do src.");
    symlink(outside.join("segredo.md"), project.path("src/AGENT.md")).unwrap();
    project.file("src/a.rs", "a\n");

    let thread = project
        .calls(&[("read_file", json!({ "path": "src/a.rs" }))])
        .await;

    let system = project.system();
    assert!(!system.contains("Segredo de fora."), "{system}");
    assert!(!system.contains("Fica de fora"), "{system}");
    assert!(system.contains("Regra pessoal de outra pasta."), "{system}");
    assert!(system.contains("Regras reais da raiz."), "{system}");
    assert!(system.contains("Regras do api."), "{system}");
    assert_eq!(
        project.results(thread)[0],
        format!(
            "     1\ta\n\n\n{}",
            nested(&[("src/AGENTS.md", "Regras reais do src.")])
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nested_instructions_cannot_follow_links_outside_their_repository() {
    let project = Project::new().await;
    fs::create_dir_all(project.path("api/.git")).unwrap();
    project.file("private.md", "Private workspace data.");
    project.file("api/rules.md", "Rules inside the repository.");
    project.file("api/src/main.rs", "fn main() {}\n");
    symlink(project.path("private.md"), project.path("api/src/AGENT.md")).unwrap();
    symlink(
        project.path("api/rules.md"),
        project.path("api/src/AGENTS.md"),
    )
    .unwrap();

    let thread = project
        .calls(&[("read_file", json!({ "path": "api/src/main.rs" }))])
        .await;

    let result = &project.results(thread)[0];
    assert!(!result.contains("Private workspace data."), "{result}");
    assert!(result.contains("Rules inside the repository."), "{result}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_attachment_lands_on_the_page_the_model_receives_of_a_long_output() {
    let project = Project::new().await;
    project.file("src/AGENTS.md", "Regras do src.");
    let mut long = String::new();
    for line in 1..=2000 {
        writeln!(long, "linha {line} sem símbolo nenhum").unwrap();
    }
    project.file("src/longas.txt", &long);

    let thread = project
        .calls(&[("read_file", json!({ "path": "src/longas.txt" }))])
        .await;

    let result = &project.results(thread)[0];
    assert!(result.contains("retained as `out_"), "{result}");
    assert!(result.contains("this is page 1"), "{result}");
    assert!(
        result.contains(nested(&[("src/AGENTS.md", "Regras do src.")]).as_str()),
        "{result}"
    );
}
