//! Os plugins do Claude Code num turno de provider (I06, I14, I15 e I53 do grill do M4b): o
//! Trama acha os plugins que o Claude Code instalou em `~/.claude/plugins` e roda os hooks dos
//! habilitados, com a raiz e a pasta de dados de cada um. O HOME do runtime é temporário, com um
//! `~/.claude/plugins` falso montado pelo teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{StopReason, TurnState};
use trama_runtime::TurnEvent;

/// Um checkout, um `~/.claude/plugins` falso e um modelo que chama o `terminal`.
struct Scene {
    server: TestServer,
    env: Env,
    /// Onde os hooks deixam marcas.
    scratch: TempDir,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    fn plugins(&self) -> PathBuf {
        self.env.home().join(".claude/plugins")
    }

    fn user(&self) -> PathBuf {
        self.env.home().join(".claude/settings.json")
    }

    /// O `.claude/settings.json` do checkout, pelo caminho sem symlinks que o banco guarda.
    fn project(&self) -> PathBuf {
        fs::canonicalize(self.env.project())
            .unwrap()
            .join(".claude/settings.json")
    }

    fn instance(&self) -> PathBuf {
        self.env.runtime.instance().settings()
    }

    fn workspace(&self) -> PathBuf {
        self.env.project().join(".trama/settings.json")
    }

    /// Instala o plugin `id` (`nome@marketplace`) na versão `1.0.0` do cache, com os arquivos
    /// dados, relativos à raiz dele, e o registra no `installed_plugins.json` no escopo do
    /// usuário. Devolve a raiz.
    fn install(&self, id: &str, files: &[(&str, Value)]) -> PathBuf {
        let (name, marketplace) = id.split_once('@').unwrap();
        let root = self
            .plugins()
            .join("cache")
            .join(marketplace)
            .join(name)
            .join("1.0.0");
        fs::create_dir_all(&root).unwrap();
        for (path, contents) in files {
            write(&root.join(path), contents);
        }
        let registry = self.plugins().join("installed_plugins.json");
        let mut installed = fs::read_to_string(&registry).map_or_else(
            |_| json!({ "version": 2, "plugins": {} }),
            |text| serde_json::from_str(&text).unwrap(),
        );
        installed["plugins"][id] = json!([{
            "scope": "user",
            "installPath": root,
            "version": "1.0.0",
            "installedAt": "2026-11-01T10:00:00.000Z",
            "lastUpdated": "2026-11-01T10:00:00.000Z",
        }]);
        write(&registry, &installed);
        root
    }

    /// Roda um turno em que o modelo chama o `terminal` uma vez e para. Devolve os eventos.
    async fn terminal(&self) -> Vec<TurnEvent> {
        self.server.reply(Reply::sse(
            message_start("msg_0", 10)
                + &tool_use_block(0, "toolu_0", "terminal", &json!({ "command": "true" }))
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_fim", 10)
                + &text_block(0, &["Pronto."])
                + &message_end("end_turn", 1),
        ));
        let (events, outcome) = finish(self.env.start("Rode").await).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        events
    }
}

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = match contents {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    fs::write(file, text).unwrap();
}

/// Um bloco `hooks/hooks.json` com um `PreToolUse` no `Bash` que roda os hooks.
fn on_bash(hooks: &[Value]) -> Value {
    json!({ "hooks": { "PreToolUse": [{ "matcher": "Bash", "hooks": hooks }] } })
}

/// Os problemas de hooks que o turno avisou.
fn left_out(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::HooksLeftOut { problems } => Some(problems.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_of_an_installed_plugin_run_with_its_root_and_data() {
    let scene = Scene::new().await;
    let shell = scene.scratch("shell");
    let exec = scene.scratch("exec");
    let script = format!(
        "printf '%s\\n%s\\n%s' \"$CLAUDE_PLUGIN_ROOT\" \"$CLAUDE_PLUGIN_DATA\" \"$TRAMA_PLUGIN_ROOT\" > '{}'",
        shell.display()
    );
    let root = scene.install(
        "marcas@loja",
        &[
            ("scripts/hook.sh", json!(script)),
            (
                "hooks/hooks.json",
                on_bash(&[
                    json!({ "type": "command", "command": "bash \"${CLAUDE_PLUGIN_ROOT}\"/scripts/hook.sh" }),
                    json!({
                        "type": "command",
                        "command": "cp",
                        "args": ["${CLAUDE_PLUGIN_ROOT}/scripts/hook.sh", exec],
                    }),
                ]),
            ),
        ],
    );

    let events = scene.terminal().await;

    assert_eq!(left_out(&events), Vec::<String>::new());
    let data = scene.plugins().join("data/marcas-loja");
    assert_eq!(
        fs::read_to_string(&shell).unwrap(),
        format!("{}\n{}\n{}", root.display(), data.display(), root.display()),
    );
    assert_eq!(fs::read_to_string(&exec).unwrap(), script);
    assert!(data.is_dir(), "a pasta de dados do plugin não foi criada");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_command_in_two_plugins_is_two_hooks() {
    let scene = Scene::new().await;
    let marks = scene.scratch("marcas");
    let script = format!(
        "printf '%s\\n' \"$CLAUDE_PLUGIN_ROOT\" >> '{}'",
        marks.display()
    );
    let hook = json!({ "type": "command", "command": "bash \"${CLAUDE_PLUGIN_ROOT}/hook.sh\"" });
    let files = [
        ("hook.sh", json!(script)),
        ("hooks/hooks.json", on_bash(&[hook])),
    ];
    let first = scene.install("primeiro@loja", &files);
    let second = scene.install("segundo@loja", &files);
    let same = format!("bash \"{}/hook.sh\"", first.display());
    write(
        &scene.user(),
        &json!({ "hooks": on_bash(&[json!({ "type": "command", "command": same })])["hooks"] }),
    );

    scene.terminal().await;

    let mut ran: Vec<String> = fs::read_to_string(&marks)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    ran.sort();
    assert_eq!(
        ran,
        [String::new(), second.display().to_string()],
        "o hook do primeiro plugin, igual ao do usuário, não rodou só uma vez, com o do usuário, \
         ou o do segundo plugin não rodou"
    );
}

/// Um plugin `id` cujo hook cria a marca; devolve a marca.
fn marking(scene: &Scene, id: &str, manifest: &Value) -> PathBuf {
    let mark = scene.scratch(id);
    let touch = json!({ "type": "command", "command": format!("touch '{}'", mark.display()) });
    scene.install(
        id,
        &[
            (".claude-plugin/plugin.json", manifest.clone()),
            ("hooks/hooks.json", on_bash(&[touch])),
        ],
    );
    mark
}

/// Se a marca existe, e a apaga para o próximo turno.
fn ran(mark: &Path) -> bool {
    fs::remove_file(mark).is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn enabled_plugins_add_up_key_by_key_with_the_trama_on_top() {
    let scene = Scene::new().await;
    let on = marking(&scene, "ligado@loja", &json!({ "name": "ligado" }));
    let off = marking(
        &scene,
        "desligado@loja",
        &json!({ "name": "desligado", "defaultEnabled": false }),
    );

    scene.terminal().await;
    assert_eq!(
        (ran(&on), ran(&off)),
        (true, false),
        "o defaultEnabled não valeu"
    );

    write(
        &scene.user(),
        &json!({ "enabledPlugins": { "ligado@loja": false, "desligado@loja": true } }),
    );
    scene.terminal().await;
    assert_eq!(
        (ran(&on), ran(&off)),
        (false, true),
        "o usuário não venceu o manifesto"
    );

    write(
        &scene.project(),
        &json!({ "enabledPlugins": { "ligado@loja": true } }),
    );
    scene.terminal().await;
    assert_eq!(
        (ran(&on), ran(&off)),
        (true, true),
        "o projeto não venceu o usuário"
    );

    write(
        &scene.instance(),
        &json!({ "enabledPlugins": { "ligado@loja": false, "desligado@loja": false } }),
    );
    write(
        &scene.workspace(),
        &json!({ "enabledPlugins": { "desligado@loja": true } }),
    );
    scene.terminal().await;
    assert_eq!(
        (ran(&on), ran(&off)),
        (false, true),
        "as settings do Trama não ficaram por cima, com o workspace na frente da instância"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_claude_code_setting_turns_the_plugins_off() {
    let scene = Scene::new().await;
    let mark = marking(&scene, "marcas@loja", &json!({ "name": "marcas" }));
    write(
        &scene.instance(),
        &json!({ "claude_code": { "enabled": false } }),
    );

    scene.terminal().await;

    assert!(
        !ran(&mark),
        "o hook do plugin rodou com as fontes do Claude Code desligadas"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_key_of_the_manifest_adds_files_and_inline_blocks_to_the_default_file() {
    let scene = Scene::new().await;
    let touch = |name: &str| json!({ "type": "command", "command": format!("touch '{}'", scene.scratch(name).display()) });
    let inline = on_bash(&[touch("inline")])["hooks"].clone();
    let root = scene.install(
        "varios@loja",
        &[
            ("hooks/hooks.json", on_bash(&[touch("padrao")])),
            ("config/extra.json", on_bash(&[touch("arquivo")])),
            ("config/sem_chave.json", on_bash(&[touch("nunca")])["hooks"].clone()),
            (
                ".claude-plugin/plugin.json",
                json!({
                    "name": "varios",
                    "hooks": ["./config/extra.json", inline, "./config/sem_chave.json", "../fora.json", "./falta.json"],
                }),
            ),
        ],
    );

    let events = scene.terminal().await;

    for name in ["padrao", "arquivo", "inline"] {
        assert!(scene.scratch(name).exists(), "o hook `{name}` não rodou");
    }
    assert!(!scene.scratch("nunca").exists());
    let manifest = root
        .join(".claude-plugin/plugin.json")
        .display()
        .to_string();
    assert_eq!(
        left_out(&events),
        [
            format!(
                "plugin `varios@loja`, {}: falta a chave `hooks` com os eventos, e os hooks do \
                 arquivo ficam de fora",
                root.join("config/sem_chave.json").display()
            ),
            format!(
                "plugin `varios@loja`, {manifest}: o caminho `../fora.json` do `hooks` não começa \
                 por `./`, e os hooks dele ficam de fora"
            ),
            format!(
                "plugin `varios@loja`, {manifest}: o caminho `./falta.json` do `hooks` não existe, \
                 e os hooks dele ficam de fora"
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_install_counts_only_in_its_checkout() {
    let scene = Scene::new().await;
    let here = marking(&scene, "aqui@loja", &json!({}));
    let there = marking(&scene, "la@loja", &json!({}));
    let registry = scene.plugins().join("installed_plugins.json");
    let mut installed: Value =
        serde_json::from_str(&fs::read_to_string(&registry).unwrap()).unwrap();
    for (id, project) in [
        ("aqui@loja", scene.env.project()),
        ("la@loja", scene.scratch("outro")),
    ] {
        let record = &mut installed["plugins"][id][0];
        record["scope"] = json!("project");
        record["projectPath"] = json!(project);
    }
    write(&registry, &installed);

    scene.terminal().await;

    assert_eq!((ran(&here), ran(&there)), (true, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_hold_in_a_plugin_is_left_out_with_a_warning() {
    let scene = Scene::new().await;
    let mark = marking(&scene, "bom@loja", &json!({}));
    let broken = scene.install(
        "quebrado@loja",
        &[(".claude-plugin/plugin.json", json!("{ quebrado"))],
    );
    let odd = scene.install(
        "estranho@loja",
        &[
            (
                ".claude-plugin/plugin.json",
                json!({ "hooks": [3, "./ligacao"] }),
            ),
            ("hooks/hooks.json", json!(["não é objeto"])),
        ],
    );
    std::os::unix::fs::symlink(scene.scratch("fora"), odd.join("ligacao")).unwrap();
    write(&scene.scratch("fora"), &on_bash(&[]));
    let registry = scene.plugins().join("installed_plugins.json");
    let mut installed: Value =
        serde_json::from_str(&fs::read_to_string(&registry).unwrap()).unwrap();
    installed["plugins"]["sumido@loja"] = json!({ "installPath": scene.scratch("sumido") });
    installed["plugins"]["sem_pasta@loja"] = json!([{ "scope": "user" }]);
    write(&registry, &installed);

    let events = scene.terminal().await;

    assert!(ran(&mark), "o plugin que vale não rodou");
    let warned = left_out(&events);
    let manifest = odd.join(".claude-plugin/plugin.json").display().to_string();
    assert_eq!(warned.len(), 6, "{warned:?}");
    assert_eq!(
        warned[0],
        format!(
            "plugin `sem_pasta@loja`, {}: o registro da instalação não tem `installPath`, e o \
             plugin fica de fora",
            registry.display()
        )
    );
    assert!(
        warned[1].starts_with(&format!(
            "plugin `quebrado@loja`, {}: não é um JSON válido",
            broken.join(".claude-plugin/plugin.json").display()
        )),
        "{warned:?}"
    );
    assert!(
        warned[1].ends_with(", e o plugin fica de fora"),
        "{warned:?}"
    );
    assert_eq!(
        warned[2],
        format!(
            "plugin `sumido@loja`, {}: a pasta da instalação não existe, e o plugin fica de fora",
            scene.scratch("sumido").display()
        )
    );
    assert_eq!(
        warned[3..],
        [
            format!(
                "plugin `estranho@loja`, {}: o arquivo precisa ser um objeto JSON, e os hooks do \
                 arquivo ficam de fora",
                odd.join("hooks/hooks.json").display()
            ),
            format!(
                "plugin `estranho@loja`, {manifest}: o `hooks` precisa ser um caminho, um objeto \
                 ou uma lista deles, e fica de fora"
            ),
            format!(
                "plugin `estranho@loja`, {manifest}: o caminho `./ligacao` do `hooks` sai da pasta \
                 do plugin, e os hooks dele ficam de fora"
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_registry_loads_no_plugin_with_a_warning() {
    let scene = Scene::new().await;
    let registry = scene.plugins().join("installed_plugins.json");
    write(&registry, &json!("{ quebrado"));
    let first = left_out(&scene.terminal().await);
    write(&registry, &json!({ "version": 2 }));
    let second = left_out(&scene.terminal().await);

    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].starts_with(&format!("{}: não é um JSON válido", registry.display())),
        "{first:?}"
    );
    assert!(first[0].ends_with(", e nenhum plugin carrega"), "{first:?}");
    assert_eq!(
        second,
        [format!(
            "{}: falta o objeto `plugins`, e nenhum plugin carrega",
            registry.display()
        )]
    );
}
