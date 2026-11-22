//! As skills no `trama` de ponta a ponta (I11, I44, I53 do grill do M4b): o `trama skills list`
//! mostra as skills do diretório atual com a origem, o `trama settings check` avisa o que está
//! errado nos `SKILL.md`, e o `trama run "/nome args"` invoca a skill, com os avisos do
//! `UserPromptExpansion` no stderr.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::SystemClock;
use trama_db::Db;

/// Grava `text` no `SKILL.md` de `folder`, dentro de `skills`, e devolve o caminho dele.
fn skill(skills: &Path, folder: &str, text: &str) -> PathBuf {
    let dir = skills.join(folder);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("SKILL.md");
    fs::write(&file, text).unwrap();
    file
}

/// Abre o projeto como workspace no banco da instância, como o `trama run` abriria.
fn open_workspace(cli: &Cli) {
    fs::create_dir_all(cli.instance()).unwrap();
    let mut db = Db::open(&cli.instance().join("trama.db"), SystemClock).unwrap();
    db.open_workspace(&cli.project()).unwrap();
}

/// O projeto pelo caminho que o banco guarda, canonicalizado.
fn project(cli: &Cli) -> PathBuf {
    fs::canonicalize(cli.project()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn skills_list_shows_each_skill_with_its_origin_and_warns_about_broken_files() {
    let cli = Cli::new();
    open_workspace(&cli);
    let pdf = skill(
        &cli.home().join(".agents/skills"),
        "pdf",
        "---\ndescription: Lê PDFs\n---\nLê.",
    );
    let deploy = skill(
        &cli.home().join(".claude/skills"),
        "deploy",
        "---\ndisable-model-invocation: true\n---\nPublica.",
    );
    let broken = skill(
        &project(&cli).join(".trama/skills"),
        "revisa",
        "---\nname: [revisa\n---\nRevisa.",
    );

    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["skills", "list"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(
        stdout(&listed),
        format!(
            "deploy\tpessoal (só por /nome)\t{}\npdf\tpessoal\t{}\nrevisa\tprojeto\t{}\n",
            deploy.display(),
            pdf.display(),
            broken.display()
        )
    );
    let warnings = stderr(&listed);
    assert!(
        warnings.starts_with(&format!(
            "aviso: skill em {}: o frontmatter não é um YAML válido",
            broken.display()
        )),
        "{warnings}"
    );
    assert_eq!(warnings.lines().count(), 1, "{warnings}");
}

#[tokio::test(flavor = "multi_thread")]
async fn skills_list_prints_json_and_outside_a_workspace_only_the_personal_skills() {
    let cli = Cli::new();
    let pdf = skill(
        &cli.home().join(".agents/skills"),
        "pdf",
        "---\ndescription: Lê PDFs\nuser-invocable: false\n---\nLê.",
    );
    skill(
        &cli.project().join(".trama/skills"),
        "revisa",
        "---\ndescription: Revisa\n---\nRevisa.",
    );

    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["skills", "list", "--json"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(stderr(&listed), "");
    let shown: Value = serde_json::from_str(&stdout(&listed)).unwrap();
    assert_eq!(
        shown,
        json!([{
            "name": "pdf",
            "description": "Lê PDFs",
            "source": "personal",
            "path": pdf.display().to_string(),
            "user_invocable": false,
            "model_invocable": true,
        }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn skills_list_reads_the_skill_folders_of_the_workspace_settings() {
    let cli = Cli::new();
    open_workspace(&cli);
    skill(
        &cli.home().join(".agents/skills"),
        "pdf",
        "---\ndescription: Lê PDFs\n---\nLê.",
    );
    let own = skill(
        &project(&cli).join("skills"),
        "doc",
        "---\ndescription: Escreve\nuser-invocable: false\ndisable-model-invocation: true\n---\n",
    );
    let settings = project(&cli).join(".trama/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        json!({ "skills": { "directories": ["skills"] } }).to_string(),
    )
    .unwrap();

    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["skills", "list"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(
        stdout(&listed),
        format!("doc\tprojeto (ninguém invoca)\t{}\n", own.display())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_about_the_skill_problems_and_still_passes() {
    let cli = Cli::new();
    let repository = project(&cli).join("app");
    fs::create_dir_all(repository.join(".git")).unwrap();
    open_workspace(&cli);
    let broken = skill(
        &cli.home().join(".agents/skills"),
        "pdf",
        "---\nuser-invocable: talvez\n---\nLê.",
    );
    let nested = skill(&repository.join(".claude/skills"), "Revisa", "Revisa.");

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    let warnings: Vec<String> = stderr(&checked).lines().map(str::to_owned).collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].starts_with(&format!("aviso: skill em {}: ", nested.display())),
        "{warnings:?}"
    );
    assert!(warnings[0].contains("`Revisa`"), "{warnings:?}");
    assert!(
        warnings[1].starts_with(&format!(
            "aviso: skill em {}: o campo `user-invocable`",
            broken.display()
        )),
        "{warnings:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_with_broken_settings_does_not_read_the_skills() {
    let cli = Cli::new();
    open_workspace(&cli);
    skill(
        &cli.home().join(".agents/skills"),
        "pdf",
        "---\nuser-invocable: talvez\n---\nLê.",
    );
    let settings = cli.instance().join("settings.json");
    fs::write(
        &settings,
        json!({ "skills": { "directories": "skills" } }).to_string(),
    )
    .unwrap();

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(2), "{}", stderr(&checked));
    let text = stderr(&checked);
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("`skills.directories`"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_outside_a_workspace_warns_about_the_personal_skills() {
    let cli = Cli::new();
    let broken = skill(
        &cli.home().join(".agents/skills"),
        "pdf",
        "---\nhooks: [Stop]\n---\nLê.",
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    assert!(
        stderr(&checked).starts_with(&format!(
            "aviso: skill em {}: o campo `hooks`",
            broken.display()
        )),
        "{}",
        stderr(&checked)
    );
}

/// As settings da instância com um hook `UserPromptExpansion` do `deploy` que roda `body` em bash.
fn expansion_hook(cli: &Cli, body: &str) -> PathBuf {
    let hook = cli.dir.path().join("expansao.sh");
    fs::write(&hook, format!("#!/bin/bash\n{body}\n")).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({ "hooks": { "UserPromptExpansion": [{
            "matcher": "deploy",
            "hooks": [{ "type": "command", "command": hook.display().to_string() }],
        }] } })
        .to_string(),
    )
    .unwrap();
    hook
}

#[tokio::test(flavor = "multi_thread")]
async fn run_with_a_skill_name_sends_the_body_and_shows_the_expansion_hook_on_stderr() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Publicado."]) + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    skill(
        &cli.home().join(".agents/skills"),
        "deploy",
        "---\ndescription: Publica\n---\nPublique em $0.",
    );
    let hook = expansion_hook(&cli, "echo 'Siga o checklist.'");

    let run = output(cli.trama(&server).args(["run", "/deploy prod"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Publicado.\n");
    let line = format!(
        "· hook UserPromptExpansion em deploy `{}` acrescentou contexto: Siga o checklist.",
        hook.display()
    );
    assert!(
        stderr(&run).lines().any(|shown| shown == line),
        "{}",
        stderr(&run)
    );
    let request = server.requests()[0].json().to_string();
    assert!(request.contains("Publique em prod."), "{request}");
    assert!(request.contains("Siga o checklist."), "{request}");
}

#[tokio::test(flavor = "multi_thread")]
async fn run_fails_with_the_reason_when_the_expansion_hook_blocks() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    skill(
        &cli.home().join(".agents/skills"),
        "deploy",
        "---\ndescription: Publica\n---\nPublique.",
    );
    expansion_hook(&cli, "echo 'sem aprovação' >&2\nexit 2");

    let run = output(cli.trama(&server).args(["run", "/deploy prod"])).await;

    assert_eq!(run.status.code(), Some(3), "{}", stderr(&run));
    assert_eq!(stdout(&run), "");
    assert!(
        stderr(&run).contains(
            "um hook UserPromptExpansion recusou o `/deploy`, e o prompt não foi enviado: sem \
             aprovação"
        ),
        "{}",
        stderr(&run)
    );
    assert_eq!(server.requests().len(), 0);
}
