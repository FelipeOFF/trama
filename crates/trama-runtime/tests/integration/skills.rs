//! As skills no turno de provider pela API do runtime (I10, I12, I22 e I53 do grill do M4b): o
//! prompt de sistema lista as skills das pastas pessoais e do projeto, o modelo roteirizado as
//! carrega pela tool `skill`, e cada invocação fica gravada na thread e conta para o orçamento da
//! listagem.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::xprotect;
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ThreadId, TurnState};
use trama_runtime::{Options, Prompt, SKILL_DIRECTORIES_SETTING, SKILL_LISTING_BUDGET_SETTING};

/// Um projeto aberto como workspace, com a pasta home e um modelo roteirizado.
struct Project {
    server: TestServer,
    env: Env,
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

    /// Grava `text` no `SKILL.md` de `folder`, dentro de `skills`, e devolve o caminho dele.
    fn skill(skills: &Path, folder: &str, text: &str) -> PathBuf {
        let dir = skills.join(folder);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("SKILL.md");
        fs::write(&file, text).unwrap();
        file
    }

    fn personal(&self) -> PathBuf {
        self.env.home().join(".agents/skills")
    }

    fn project(&self) -> PathBuf {
        self.env.project().join(".trama/skills")
    }

    fn answer(&self) {
        self.server.reply(Reply::sse(
            message_start("msg_t", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
    }

    /// O modelo chama a tool `skill` com `input` e depois responde.
    fn call(&self, input: &Value) {
        self.server.reply(Reply::sse(
            message_start("msg_s", 10)
                + &tool_use_block(0, "toolu_1", "skill", input)
                + &message_end("tool_use", 5),
        ));
        self.answer();
    }

    /// Roda um turno numa thread nova com o prompt e devolve a thread.
    async fn turn(&self, prompt: &str) -> ThreadId {
        let handle = self.env.start(prompt).await;
        let thread = handle.thread();
        let (_, outcome) = finish(handle).await;
        assert!(
            matches!(outcome.turn.state, TurnState::Completed { .. }),
            "{outcome:?}"
        );
        thread
    }

    fn request(&self, index: usize) -> Value {
        common::without_checkout_path(&self.server.requests()[index].json())
    }

    /// O `system` do request.
    fn system(&self, index: usize) -> String {
        common::system_text(&self.request(index)).unwrap()
    }

    fn tools(&self, index: usize) -> Vec<String> {
        self.request(index)["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// O resultado da tool que o request seguinte à chamada leva ao modelo.
    fn result(&self, index: usize) -> (String, bool) {
        let result = &self.request(index)["messages"][2]["content"][0];
        assert_eq!(result["tool_use_id"], "toolu_1");
        (
            result["content"].as_str().unwrap().to_owned(),
            result["is_error"].as_bool().unwrap(),
        )
    }
}

fn frontmatter(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\nO corpo de {name}.\n")
}

/// A seção das skills do prompt de sistema, do título até o fim.
fn section(system: &str) -> &str {
    let start = system
        .find("## Skills\n")
        .expect("o system não tem a seção das skills");
    &system[start..]
}

/// The entry of the built-in `trama-help` skill (L85), which every listing has.
fn help() -> String {
    entry(
        "trama-help",
        Some(
            "Answers how to use Trama, the app this conversation runs in, from its product \
             guide. Load it when the person asks how to do something in Trama, about its \
             features, keys or settings, or mentions the `trama://skill/trama-help` link.",
        ),
        "builtin",
    )
}

fn entry(name: &str, description: Option<&str>, source: &str) -> String {
    let description = description
        .map(|text| format!("<description>{text}</description>\n"))
        .unwrap_or_default();
    format!("<skill>\n<name>{name}</name>\n{description}<source>{source}</source>\n</skill>\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_lists_the_personal_and_project_skills_the_model_can_load() {
    let project = Project::new().await;
    Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    Project::skill(
        &project.env.home().join(".claude/skills"),
        "deploy",
        "---\ndescription: Publica\ndisable-model-invocation: true\n---\nPublica.",
    );
    Project::skill(
        &project.project(),
        "revisa",
        "---\ndescription: Revisa o diff\nwhen_to_use: antes do merge\n---\nRevisa.",
    );
    project.answer();

    project.turn("Oi").await;

    let system = project.system(0);
    assert_eq!(
        section(&system),
        format!(
            "## Skills\n\n\
             Skills are folders of instructions for specific kinds of tasks, from the person's \
             own folders (`personal`), from the project (`project`), from a Claude Code \
             plugin (`plugin`, named `plugin:skill`) or shipped with Trama (`builtin`). When a \
             task matches the description of a skill below, load the skill with the `skill` \
             tool before starting the task, then follow its instructions. Only the skills \
             listed here are available.\n\n\
             <available_skills>\n{}{}{}</available_skills>",
            entry("pdf", Some("Lê PDFs"), "personal"),
            entry("revisa", Some("Revisa o diff antes do merge"), "project"),
            help(),
        )
    );
    assert!(system.contains("## Environment\n"), "{system}");
    assert!(project.tools(0).contains(&"skill".to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_skills_for_the_model_only_the_built_in_help_is_listed() {
    let project = Project::new().await;
    Project::skill(
        &project.personal(),
        "deploy",
        "---\ndisable-model-invocation: true\n---\nPublica.",
    );
    project.answer();

    project.turn("Oi").await;

    assert!(
        section(&project.system(0)).ends_with(&format!(
            "<available_skills>\n{}</available_skills>",
            help()
        )),
        "{}",
        project.system(0)
    );
    assert!(project.tools(0).contains(&"skill".to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_skill_tool_returns_the_body_records_the_invocation_and_the_body_stays() {
    let project = Project::new().await;
    let file = Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    project.call(&json!({ "name": "pdf" }));

    let thread = project.turn("Leia o PDF").await;

    let (content, is_error) = project.result(1);
    assert!(!is_error, "{content}");
    assert!(project.tools(1).contains(&"skill".to_owned()));
    assert_eq!(
        content,
        format!(
            "<skill_content name=\"pdf\">\nThe skill's folder is `{}`; relative paths in these \
             instructions start there.\n\nO corpo de pdf.\n</skill_content>",
            file.parent().unwrap().display()
        )
    );
    let invocations = project
        .env
        .other_connection()
        .skill_invocations(thread)
        .unwrap();
    assert_eq!(invocations.len(), 1);
    assert_eq!(invocations[0].name, "pdf");
    assert_eq!(invocations[0].path, file);

    project.answer();
    let next = project
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("E agora?"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(next).await;
    let messages = project.request(2)["messages"].to_string();
    assert!(messages.contains("O corpo de pdf."), "{messages}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_skill_or_one_only_the_person_invokes_is_a_tool_error() {
    let project = Project::new().await;
    Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    Project::skill(
        &project.personal(),
        "deploy",
        "---\ndisable-model-invocation: true\n---\nPublica.",
    );

    for (index, name) in ["sumiu", "deploy"].into_iter().enumerate() {
        project.call(&json!({ "name": name }));
        let thread = project.turn("Carregue").await;

        let (content, is_error) = project.result(index * 2 + 1);
        assert!(is_error, "{content}");
        assert_eq!(
            content,
            format!(
                "No skill named `{name}` is available. Load only the skills listed in \
                 <available_skills>."
            )
        );
        let invocations = project.env.other_connection().skill_invocations(thread);
        assert_eq!(invocations.unwrap(), []);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_input_without_a_name_is_a_tool_error() {
    let project = Project::new().await;
    Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    project.call(&json!({ "skill": "pdf" }));

    project.turn("Carregue").await;

    let (content, is_error) = project.result(1);
    assert!(is_error, "{content}");
    assert!(content.starts_with("Invalid input: "), "{content}");
}

#[tokio::test(flavor = "multi_thread")]
async fn over_the_budget_the_least_invoked_skills_lose_their_descriptions_first() {
    let full = [
        entry("doc", Some("Escreve docs"), "personal"),
        entry("pdf", Some("Lê PDFs"), "personal"),
        help(),
    ]
    .concat();
    let block = format!("<available_skills>\n{full}</available_skills>");
    // Uma janela de 1 milhão de tokens a 4 caracteres cada: o orçamento é o bloco menos um, com
    // meio caractere de folga para o arredondamento.
    let chars = u32::try_from(block.chars().count() - 1).unwrap();
    let budget = (f64::from(chars) + 0.5) / 4_000_000.0;
    let project =
        Project::with(|options| options.with_setting(SKILL_LISTING_BUDGET_SETTING, budget)).await;
    Project::skill(
        &project.personal(),
        "doc",
        &frontmatter("doc", "Escreve docs"),
    );
    Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    project.answer();
    project.turn("Oi").await;
    assert!(
        section(&project.system(0)).ends_with(&format!(
            "<available_skills>\n{}{}{}</available_skills>",
            entry("doc", None, "personal"),
            entry("pdf", Some("Lê PDFs"), "personal"),
            help(),
        )),
        "{}",
        project.system(0)
    );

    project.call(&json!({ "name": "doc" }));
    project.turn("Escreva a doc").await;
    project.answer();
    project.turn("Oi de novo").await;

    assert!(
        section(&project.system(3)).ends_with(&format!(
            "<available_skills>\n{}{}{}</available_skills>",
            entry("doc", Some("Escreve docs"), "personal"),
            entry("pdf", None, "personal"),
            help(),
        )),
        "{}",
        project.system(3)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_setting_replaces_the_skill_folders() {
    let project =
        Project::with(|options| options.with_setting(SKILL_DIRECTORIES_SETTING, json!(["skills"])))
            .await;
    Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    Project::skill(
        &project.env.project().join("skills"),
        "doc",
        &frontmatter("doc", "Escreve docs"),
    );
    project.answer();

    project.turn("Oi").await;

    assert!(
        section(&project.system(0)).ends_with(&format!(
            "<available_skills>\n{}{}</available_skills>",
            entry("doc", Some("Escreve docs"), "project"),
            help(),
        )),
        "{}",
        project.system(0)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_md_edited_between_turns_is_read_again_in_the_next_turn() {
    let project = Project::new().await;
    let file = Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    project.answer();
    project.turn("Oi").await;
    fs::write(&file, frontmatter("pdf", "Lê e resume PDFs")).unwrap();
    project.answer();

    project.turn("Oi de novo").await;

    assert!(
        section(&project.system(1)).contains("<description>Lê e resume PDFs</description>"),
        "{}",
        project.system(1)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_project_skills_also_come_from_each_repository_of_the_checkout() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let repository = env.project().join("app");
    fs::create_dir_all(repository.join(".git")).unwrap();
    let project = Project { server, env };
    project
        .env
        .runtime
        .open_workspace(project.env.project())
        .await
        .unwrap();
    Project::skill(
        &repository.join(".agents/skills"),
        "app",
        &frontmatter("app", "Do repositório"),
    );
    Project::skill(&project.project(), "raiz", &frontmatter("raiz", "Da raiz"));
    project.answer();

    project.turn("Oi").await;

    assert!(
        section(&project.system(0)).ends_with(&format!(
            "<available_skills>\n{}{}{}</available_skills>",
            entry("app", Some("Do repositório"), "project"),
            entry("raiz", Some("Da raiz"), "project"),
            help(),
        )),
        "{}",
        project.system(0)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_sees_the_skill_tool_as_skill_with_the_skill_field() {
    let project = Project::new().await;
    Project::skill(&project.personal(), "pdf", &frontmatter("pdf", "Lê PDFs"));
    Project::skill(&project.personal(), "docx", &frontmatter("docx", "Lê DOCX"));
    let scratch = tempfile::tempdir().unwrap();
    let seen = scratch.path().join("visto.json");
    let hook = scratch.path().join("hook.sh");
    fs::write(
        &hook,
        format!(
            "#!/bin/bash\ncat > '{}'\necho '{}'\n",
            seen.display(),
            json!({ "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "updatedInput": { "skill": "docx" },
            } })
        ),
    )
    .unwrap();
    let settings = project.env.runtime.instance().settings();
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        json!({ "hooks": { "PreToolUse": [{
            "matcher": "Skill",
            "hooks": [{ "type": "command", "command": xprotect::bash(&hook) }],
        }] } })
        .to_string(),
    )
    .unwrap();
    project.call(&json!({ "name": "pdf" }));

    project.turn("Leia o PDF").await;

    let received: Value = serde_json::from_str(&fs::read_to_string(&seen).unwrap()).unwrap();
    assert_eq!(received["tool_name"], "Skill");
    assert_eq!(received["tool_input"], json!({ "skill": "pdf" }));
    let (content, is_error) = project.result(1);
    assert!(!is_error, "{content}");
    assert!(
        content.starts_with("<skill_content name=\"docx\">"),
        "{content}"
    );
}
