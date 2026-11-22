//! Os plugins do Claude Code no `trama` de ponta a ponta (I14, I15, I44 e I53 do grill do M4b):
//! o `trama plugins list` mostra os plugins instalados, se estão ligados e o que cada um traz, e o
//! `trama settings check` avisa o que está errado neles. O binário roda com `TRAMA_HOME` e HOME
//! temporários, com um `~/.claude/plugins` falso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Cli, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::SystemClock;
use trama_db::Db;

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = match contents {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    fs::write(file, text).unwrap();
}

/// Abre o projeto como workspace no banco da instância, como o `trama run` abriria.
fn open_workspace(cli: &Cli) {
    fs::create_dir_all(cli.instance()).unwrap();
    let mut db = Db::open(&cli.instance().join("trama.db"), SystemClock).unwrap();
    db.open_workspace(&cli.project()).unwrap();
}

/// Instala o plugin `id` (`nome@marketplace`) no cache, com os arquivos dados, e o registra no
/// escopo do usuário. Devolve a raiz.
fn install(cli: &Cli, id: &str, files: &[(&str, Value)]) -> PathBuf {
    let plugins = cli.home().join(".claude/plugins");
    let (name, marketplace) = id.split_once('@').unwrap();
    let root = plugins
        .join("cache")
        .join(marketplace)
        .join(name)
        .join("2.0.0");
    fs::create_dir_all(&root).unwrap();
    for (path, contents) in files {
        write(&root.join(path), contents);
    }
    let registry = plugins.join("installed_plugins.json");
    let mut installed = fs::read_to_string(&registry).map_or_else(
        |_| json!({ "version": 2, "plugins": {} }),
        |text| serde_json::from_str(&text).unwrap(),
    );
    installed["plugins"][id] =
        json!([{ "scope": "user", "installPath": root, "version": "2.0.0" }]);
    write(&registry, &installed);
    root
}

/// Um plugin com dois hooks, uma skill, um command, um servidor MCP, um agent e uma opção
/// sensível, e outro desligado nas settings da instância.
fn plugins(cli: &Cli) -> (PathBuf, PathBuf) {
    let hook = |command: &str| json!({ "type": "command", "command": command });
    let kit = install(
        cli,
        "kit@loja",
        &[
            (
                ".claude-plugin/plugin.json",
                json!({
                    "name": "kit",
                    "userConfig": {
                        "token": { "type": "string", "title": "T", "description": "T", "sensitive": true },
                    },
                    "mcpServers": { "extra": { "command": "extra" } },
                }),
            ),
            (
                "hooks/hooks.json",
                json!({ "hooks": {
                    "PreToolUse": [{ "matcher": "Bash", "hooks": [hook("a"), hook("b")] }],
                } }),
            ),
            ("skills/deploy/SKILL.md", json!("Publica.")),
            ("commands/status.md", json!("Status.")),
            ("agents/revisor.md", json!("Revisa.")),
            (
                ".mcp.json",
                json!({ "mcpServers": { "api": { "command": "api" } } }),
            ),
        ],
    );
    let old = install(
        cli,
        "velho@loja",
        &[("skills/antiga/SKILL.md", json!("Antiga."))],
    );
    write(
        &cli.instance().join("settings.json"),
        &json!({ "enabledPlugins": { "velho@loja": false } }),
    );
    (kit, old)
}

#[tokio::test(flavor = "multi_thread")]
async fn plugins_list_shows_each_plugin_whether_it_is_on_and_what_it_brings() {
    let cli = Cli::new();
    open_workspace(&cli);
    let (kit, old) = plugins(&cli);

    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["plugins", "list"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(
        stderr(&listed),
        format!(
            "aviso: plugin `kit@loja`, {}: a opção sensível `token` fica vazia, porque o Trama \
             não lê o cofre do sistema onde o Claude Code a guarda\n",
            kit.join(".claude-plugin/plugin.json").display()
        )
    );
    assert_eq!(
        stdout(&listed),
        format!(
            "kit@loja\tligado\t2.0.0\t{}\n\
             \thooks: 2\n\
             \tskills: kit:deploy, kit:status\n\
             \tservidores MCP: api, extra\n\
             \tagents, que o Trama não carrega: revisor\n\
             velho@loja\tdesligado em {}\t2.0.0\t{}\n\
             \tskills: velho:antiga\n",
            kit.display(),
            cli.instance().join("settings.json").display(),
            old.display(),
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn plugins_list_prints_json_and_says_when_the_claude_code_sources_are_off() {
    let cli = Cli::new();
    let (kit, _) = plugins(&cli);

    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["plugins", "list", "--json"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    let shown: Value = serde_json::from_str(&stdout(&listed)).unwrap();
    assert_eq!(
        shown[0],
        json!({
            "id": "kit@loja",
            "name": "kit",
            "enabled": true,
            "decided_in": null,
            "version": "2.0.0",
            "root": kit.display().to_string(),
            "data": cli.home().join(".claude/plugins/data/kit-loja").display().to_string(),
            "hooks": 2,
            "skills": ["kit:deploy", "kit:status"],
            "mcp_servers": ["api", "extra"],
            "agents": ["revisor"],
            "options": [{ "key": "token", "sensitive": true }],
        })
    );
    assert_eq!(shown[1]["enabled"], false);
    assert_eq!(
        shown[1]["decided_in"],
        cli.instance().join("settings.json").display().to_string()
    );

    write(
        &cli.instance().join("settings.json"),
        &json!({ "claude_code": { "enabled": false } }),
    );
    let listed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["plugins", "list"]),
    )
    .await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(stdout(&listed), "");
    assert_eq!(
        stderr(&listed),
        "aviso: a `claude_code.enabled` desligada deixa de fora as fontes do Claude Code, e \
         nenhum plugin carrega\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_about_the_enabled_plugins_and_still_passes() {
    let cli = Cli::new();
    open_workspace(&cli);
    let (kit, _) = plugins(&cli);
    write(
        &kit.join("hooks/hooks.json"),
        &json!({ "hooks": { "Stop": [{ "hooks": [{ "type": "agent", "prompt": "Pode?" }] }] } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    let warned = stderr(&checked);
    assert!(
        warned.contains(&format!(
            "aviso: plugin `kit@loja`, {}: a opção sensível `token` fica vazia",
            kit.join(".claude-plugin/plugin.json").display()
        )),
        "{warned}"
    );
    assert!(
        warned.contains(&format!(
            "aviso: o hook `agent` do Stop em {} é aceito e ainda não roda no Trama",
            kit.join("hooks/hooks.json").display()
        )),
        "{warned}"
    );
}
