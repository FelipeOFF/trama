//! As fontes dos hooks no `trama` de ponta a ponta (I05, I44, I47, I53 do grill do M4b): o
//! `trama hooks list` mostra os hooks das settings do Trama e dos arquivos do Claude Code com a
//! origem de cada um, e o `trama settings check` avisa o que está errado nos arquivos do Claude
//! Code. O binário roda com `TRAMA_HOME` e HOME temporários, com um `~/.claude` falso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Cli, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::SystemClock;
use trama_db::Db;

/// Grava `settings` em `file`, criando a pasta.
fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

/// Abre o projeto como workspace no banco da instância, como o `trama run` abriria, e devolve a
/// raiz do checkout pelo caminho que o banco guarda.
fn open_workspace(cli: &Cli) -> PathBuf {
    fs::create_dir_all(cli.instance()).unwrap();
    let mut db = Db::open(&cli.instance().join("trama.db"), SystemClock).unwrap();
    db.open_workspace(&cli.project()).unwrap();
    fs::canonicalize(cli.project()).unwrap()
}

/// Um bloco `hooks` com um grupo do evento.
fn hooks(event: &str, matcher: Option<&str>, handlers: &[Value]) -> Value {
    let mut group = json!({ "hooks": handlers });
    if let Some(matcher) = matcher {
        group["matcher"] = matcher.into();
    }
    json!({ "hooks": { event: [group] } })
}

fn command(command: &str) -> Value {
    json!({ "type": "command", "command": command })
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_list_shows_each_hook_with_the_event_the_matcher_the_type_and_the_origin() {
    let cli = Cli::new();
    let checkout = open_workspace(&cli);
    let instance = cli.instance().join("settings.json");
    let user = cli.home().join(".claude/settings.json");
    let local = checkout.join(".claude/settings.local.json");
    let workspace = checkout.join(".trama/settings.json");
    let project = checkout.join(".claude/settings.json");
    write(
        &instance,
        &hooks("PreToolUse", Some("Bash"), &[command("./confere.sh")]),
    );
    write(&workspace, &hooks("Stop", None, &[command("avisa")]));
    write(&project, &hooks("Stop", None, &[command("avisa")]));
    let mut claude = hooks(
        "PostToolUse",
        Some("Edit|Write"),
        &[
            json!({ "type": "command", "command": "prettier", "args": ["--write"] }),
            json!({ "type": "http", "url": "http://127.0.0.1:1/x" }),
        ],
    );
    claude["model"] = "opus".into();
    write(&user, &claude);
    write(
        &local,
        &hooks(
            "PreToolUse",
            None,
            &[json!({ "type": "command", "command": "./confere.sh", "timeout": 5 })],
        ),
    );

    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["hooks", "list"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(stderr(&listed), "");
    assert_eq!(
        stdout(&listed),
        format!(
            "Stop\t*\tcommand `avisa`\tworkspace\t{workspace}\n\
             PreToolUse\tBash\tcommand `./confere.sh`\tinstância\t{instance}\n\
             PreToolUse\t*\tcommand `./confere.sh`\tlocal do Claude Code\t{local}\t\
             (igual ao da instância: roda uma vez)\n\
             Stop\t*\tcommand `avisa`\tprojeto do Claude Code\t{project}\t\
             (igual ao do workspace: roda uma vez)\n\
             PostToolUse\tEdit|Write\tcommand `prettier --write`\tusuário do Claude Code\t{user}\n\
             PostToolUse\tEdit|Write\thttp `http://127.0.0.1:1/x`\tusuário do Claude Code\t{user}\n",
            workspace = workspace.display(),
            instance = instance.display(),
            local = local.display(),
            project = project.display(),
            user = user.display(),
        )
    );
}

/// O `trama hooks list --json` no projeto.
async fn list_json(cli: &Cli) -> std::process::Output {
    output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["hooks", "list", "--json"]),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_list_prints_json_and_says_when_disable_all_hooks_turns_them_off() {
    let cli = Cli::new();
    let instance = cli.instance().join("settings.json");
    let user = cli.home().join(".claude/settings.json");
    write(
        &instance,
        &hooks("Stop", Some("ignorado"), &[command("avisa")]),
    );
    write(&user, &hooks("Stop", None, &[command("avisa")]));
    let listed = list_json(&cli).await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(stderr(&listed), "");
    let shown: Value = serde_json::from_str(&stdout(&listed)).unwrap();
    assert_eq!(
        shown,
        json!([
            {
                "event": "Stop",
                "matcher": "*",
                "type": "command",
                "hook": "avisa",
                "origin": "instance",
                "file": instance.display().to_string(),
                "repeats": null,
            },
            {
                "event": "Stop",
                "matcher": "*",
                "type": "command",
                "hook": "avisa",
                "origin": "claude_user",
                "file": user.display().to_string(),
                "repeats": { "origin": "instance", "file": instance.display().to_string() },
            },
        ])
    );

    let mut disabled = hooks("Stop", None, &[command("avisa")]);
    disabled["disableAllHooks"] = true.into();
    write(&user, &disabled);
    let listed = list_json(&cli).await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(stdout(&listed), "[]\n");
    assert_eq!(
        stderr(&listed),
        format!(
            "aviso: o `disableAllHooks` em {} desliga todos os hooks\n",
            user.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_about_the_hooks_of_the_claude_code_files_and_still_passes() {
    let cli = Cli::new();
    let checkout = open_workspace(&cli);
    let user = cli.home().join(".claude/settings.json");
    let project = checkout.join(".claude/settings.json");
    let local = checkout.join(".claude/settings.local.json");
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, "{ quebrado").unwrap();
    let mut shared = hooks("PreToolUse", Some("Bash("), &[command("x")]);
    shared["permissions"] = json!({ "allow": ["Bash(ls)"] });
    write(&project, &shared);
    write(
        &local,
        &json!({ "disableAllHooks": true, "hooks": {
            "PreToolUze": [],
            "Stop": [{ "hooks": [{ "type": "agent", "prompt": "Pode?" }] }],
        } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    // O erro da regex do matcher ocupa várias linhas; cada aviso começa numa linha própria.
    let warnings: Vec<String> = stderr(&checked)
        .lines()
        .filter(|line| line.starts_with("aviso: "))
        .map(str::to_owned)
        .collect();
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert!(
        warnings[0].starts_with(&format!(
            "aviso: o arquivo do Claude Code {} não vale e fica de fora: não é um JSON válido",
            user.display()
        )),
        "{warnings:?}"
    );
    assert_eq!(
        warnings[1],
        format!(
            "aviso: o hook `hooks.PreToolUze` em {} não vale e fica de fora: o evento não existe \
             no Claude Code",
            local.display()
        )
    );
    assert!(
        warnings[2].starts_with(&format!(
            "aviso: o hook `hooks.PreToolUse[0]` em {} não vale e fica de fora: o matcher",
            project.display()
        )),
        "{warnings:?}"
    );
    assert_eq!(
        warnings[3],
        format!(
            "aviso: o hook `agent` do Stop em {} é aceito e ainda não roda no Trama",
            local.display()
        )
    );
}
