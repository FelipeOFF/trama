//! O `trama env` e o `trama auth login|status|logout env:<nome>` de ponta a ponta (R21, J46 e a
//! #117): a instância e a pasta home temporárias, a chave de cifra num arquivo e um `ssh`, um
//! `docker`, um `podman` e um `devcontainer` falsos na frente do `PATH`, que deixam uma marca se
//! algum comando os chamar. Nenhum comando conecta ao ambiente.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::{Cli, output, output_with_stdin, stderr, stdout, xprotect};
use serde_json::{Value, json};
use tokio::process::Command;
use trama_core::SystemClock;
use trama_db::Db;

/// O texto dos executáveis falsos: deixam a marca ao lado deles e falham.
const CONNECTS: &str = "#!/bin/sh\ntouch \"$(dirname \"$0\")/chamado\"\nexit 1\n";

const PRIVATE_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAAchave-do-teste\n-----END OPENSSH PRIVATE KEY-----\n";

/// Um teste com os executáveis falsos que conectariam ao ambiente.
struct Remote {
    cli: Cli,
}

impl Remote {
    fn new() -> Self {
        let cli = Cli::new();
        for name in ["ssh", "docker", "podman", "devcontainer"] {
            xprotect::known_executable(&cli.dir.path().join("bin").join(name), CONNECTS);
        }
        Self { cli }
    }

    /// O `trama` com a instância, a chave num arquivo e os falsos na frente do `PATH`.
    fn trama(&self) -> Command {
        let path = format!(
            "{}:{}",
            self.cli.dir.path().join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut command = self.cli.auth();
        command.env("PATH", path);
        command
    }

    async fn run(&self, args: &[&str]) -> Output {
        let ran = output(self.trama().args(args)).await;
        self.assert_nothing_connected();
        ran
    }

    async fn run_with_stdin(&self, args: &[&str], input: &str) -> Output {
        let ran = output_with_stdin(self.trama().args(args), input).await;
        self.assert_nothing_connected();
        ran
    }

    fn assert_nothing_connected(&self) {
        assert!(
            !self.cli.dir.path().join("bin").join("chamado").exists(),
            "um comando do ambiente rodou"
        );
    }

    fn instance_file(&self) -> PathBuf {
        self.cli.instance().join("settings.json")
    }

    fn workspace_file(&self) -> PathBuf {
        self.cli.project().join(".trama").join("settings.json")
    }

    /// Abre o projeto como workspace e devolve a raiz dele.
    fn open_workspace(&self) -> PathBuf {
        fs::create_dir_all(self.cli.instance()).unwrap();
        let mut db = Db::open(&self.cli.instance().join("trama.db"), SystemClock).unwrap();
        db.open_workspace(&self.cli.project()).unwrap();
        fs::canonicalize(self.cli.project()).unwrap()
    }
}

fn read(file: &Path) -> Value {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

fn ok(ran: &Output) {
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(ran));
}

fn usage(ran: &Output) {
    assert_eq!(ran.status.code(), Some(2), "{}", stdout(ran));
}

#[tokio::test(flavor = "multi_thread")]
async fn add_writes_each_kind_in_the_instance_and_with_workspace_in_the_workspace_file() {
    let remote = Remote::new();
    remote.open_workspace();

    let ssh = remote.run(&["env", "add", "vps", "ssh", "ana@vps"]).await;
    let docker = remote
        .run(&[
            "env",
            "add",
            "app",
            "docker",
            "app-1",
            "--docker-command",
            "podman",
        ])
        .await;
    let dev = remote
        .run(&[
            "env",
            "add",
            "dev",
            "devcontainer",
            "/projeto",
            "--workspace",
        ])
        .await;

    ok(&ssh);
    ok(&docker);
    ok(&dev);
    assert_eq!(
        stdout(&ssh),
        format!(
            "ok: o ambiente `vps` está em {}\n",
            remote.instance_file().display()
        )
    );
    assert_eq!(
        read(&remote.instance_file()),
        json!({ "environments": {
            "vps": { "kind": "ssh", "destination": "ana@vps" },
            "app": { "kind": "docker", "container": "app-1", "docker_command": "podman" },
        } })
    );
    assert_eq!(
        read(&remote.workspace_file()),
        json!({ "environments": {
            "dev": { "kind": "devcontainer", "devcontainer_path": "/projeto" },
        } })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn add_refuses_a_name_that_is_in_the_file_an_invalid_or_reserved_name_and_a_stray_flag() {
    let remote = Remote::new();
    ok(&remote.run(&["env", "add", "vps", "ssh", "ana@vps"]).await);

    let again = remote.run(&["env", "add", "vps", "ssh", "outro@vps"]).await;
    let invalid = remote.run(&["env", "add", "minha.vps", "ssh", "x"]).await;
    let reserved = remote
        .run(&["env", "add", "localmachine", "ssh", "x"])
        .await;
    let stray = remote
        .run(&[
            "env",
            "add",
            "app",
            "ssh",
            "x",
            "--docker-command",
            "podman",
        ])
        .await;
    let outside = remote
        .run(&["env", "add", "dev", "devcontainer", "/p", "--workspace"])
        .await;

    for ran in [&again, &invalid, &reserved, &stray, &outside] {
        usage(ran);
    }
    assert!(
        stderr(&again).contains("o ambiente `vps` já está em"),
        "{}",
        stderr(&again)
    );
    assert!(
        stderr(&invalid).contains("use só letras, dígitos, `_` e `-`"),
        "{}",
        stderr(&invalid)
    );
    assert!(
        stderr(&reserved).contains("é reservado"),
        "{}",
        stderr(&reserved)
    );
    assert!(
        stderr(&stray).contains("o --docker-command só vale num ambiente docker"),
        "{}",
        stderr(&stray)
    );
    assert!(
        stderr(&outside).contains("não está num workspace"),
        "{}",
        stderr(&outside)
    );
    assert_eq!(
        read(&remote.instance_file()),
        json!({ "environments": { "vps": { "kind": "ssh", "destination": "ana@vps" } } })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn path_maps_the_workspace_root_in_the_instance_even_for_an_environment_of_the_workspace() {
    let remote = Remote::new();
    let outside = remote.run(&["env", "path", "vps", "/srv/app"]).await;
    let root = remote.open_workspace();
    ok(&remote
        .run(&["env", "add", "vps", "ssh", "ana@vps", "--workspace"])
        .await);

    let unknown = remote.run(&["env", "path", "outro", "/srv/app"]).await;
    let first = remote.run(&["env", "path", "vps", "/srv/velho"]).await;
    let second = remote.run(&["env", "path", "vps", "/srv/app"]).await;
    let list = remote.run(&["env", "list"]).await;

    usage(&outside);
    assert!(
        stderr(&outside).contains("não está num workspace"),
        "{}",
        stderr(&outside)
    );
    usage(&unknown);
    assert!(stderr(&unknown).contains("`outro`"), "{}", stderr(&unknown));
    ok(&first);
    ok(&second);
    assert_eq!(
        stdout(&second),
        format!(
            "ok: no ambiente `vps`, o checkout do workspace em {} fica em /srv/app\n",
            root.display()
        )
    );
    assert_eq!(
        read(&remote.instance_file()),
        json!({ "environments": { "vps": { "paths": { root.display().to_string(): "/srv/app" } } } })
    );
    ok(&list);
    assert_eq!(
        stdout(&list),
        "NOME  TIPO  DESTINO  ÚLTIMO TESTE  CHAVE DO HOST  CAMINHO   CONEXÃO\n\
         vps   ssh   ana@vps                não aceita     /srv/app  fechada\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn list_shows_each_environment_with_its_state_and_an_empty_list_says_so() {
    let remote = Remote::new();
    let empty = remote.run(&["env", "list"]).await;
    write(
        &remote.instance_file(),
        &json!({ "environments": {
            "vps": { "kind": "ssh", "destination": "ana@vps" },
            "app": { "kind": "docker", "container": "app-1" },
            "win": { "kind": "wsl" },
        } }),
    );
    let mut db = remote.cli.db();
    db.accept_host_key("vps", "vps ssh-ed25519 AAAA").unwrap();
    db.record_environment_test("vps").unwrap();

    let list = output(remote.trama().env("TZ", "UTC").args(["env", "list"])).await;
    remote.assert_nothing_connected();

    ok(&empty);
    assert_eq!(stdout(&empty), "nenhum ambiente nas settings.\n");
    ok(&list);
    let shown = stdout(&list);
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines.len(), 4, "{shown}");
    assert_eq!(
        lines[0],
        "NOME  TIPO    DESTINO  ÚLTIMO TESTE      CHAVE DO HOST  CAMINHO  CONEXÃO"
    );
    assert_eq!(
        lines[1],
        "app   docker  app-1                      não aceita              -"
    );
    assert!(lines[2].starts_with("vps   ssh     ana@vps  20"), "{shown}");
    assert!(
        lines[2].ends_with("  aceita                  fechada"),
        "{shown}"
    );
    assert_eq!(
        lines[3],
        "win   wsl                                não aceita              -"
    );
    assert_eq!(
        stderr(&list),
        "aviso: o ambiente `win` é do tipo `wsl`, que só vale com o Trama no Windows\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_takes_the_environment_out_of_its_files_the_database_and_the_credentials() {
    let remote = Remote::new();
    let root = remote.open_workspace();
    ok(&remote
        .run(&["env", "add", "vps", "ssh", "ana@vps", "--workspace"])
        .await);
    ok(&remote.run(&["env", "add", "app", "docker", "app-1"]).await);
    ok(&remote.run(&["env", "path", "vps", "/srv/app"]).await);
    ok(&remote
        .run_with_stdin(&["auth", "login", "env:vps"], "senha-do-teste-1\n")
        .await);
    remote
        .cli
        .db()
        .accept_host_key("vps", "vps ssh-ed25519 AAAA")
        .unwrap();

    let removed = remote.run(&["env", "remove", "vps"]).await;
    let again = remote.run(&["env", "remove", "vps"]).await;
    let status = remote.run(&["auth", "status"]).await;

    ok(&removed);
    let shown = stdout(&removed);
    assert!(
        shown.contains(&remote.instance_file().display().to_string()),
        "{shown}"
    );
    assert!(shown.contains("settings.json"), "{shown}");
    assert!(
        shown.contains("o estado do ambiente `vps` saiu do banco"),
        "{shown}"
    );
    assert!(
        shown.contains("a credencial env:vps foi apagada"),
        "{shown}"
    );
    assert_eq!(
        read(&remote.instance_file()),
        json!({ "environments": { "app": { "kind": "docker", "container": "app-1" } } })
    );
    assert_eq!(
        read(&remote.workspace_file()),
        json!({ "environments": {} })
    );
    assert_eq!(remote.cli.db().environment_states().unwrap(), []);
    usage(&again);
    assert!(stderr(&again).contains("`vps`"), "{}", stderr(&again));
    assert!(!stdout(&status).contains("env:vps"), "{}", stdout(&status));
    let _ = root;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_and_a_private_key_are_kept_encrypted_shown_in_status_and_logged_out() {
    let remote = Remote::new();
    write(
        &remote.instance_file(),
        &json!({ "environments": {
            "vps": { "kind": "ssh", "destination": "ana@vps" },
            "app": { "kind": "ssh", "destination": "app" },
            "srv": { "kind": "ssh", "destination": "srv" },
        } }),
    );
    let key_file = remote.cli.dir.path().join("id_ed25519");
    fs::write(&key_file, PRIVATE_KEY).unwrap();

    let password = remote
        .run_with_stdin(&["auth", "login", "env:vps"], "senha-do-teste-2\n")
        .await;
    let from_file = remote
        .run(&[
            "auth",
            "login",
            "env:app",
            "--private-key",
            key_file.to_str().unwrap(),
        ])
        .await;
    let from_stdin = remote
        .run_with_stdin(
            &["auth", "login", "env:srv", "--private-key", "-"],
            PRIVATE_KEY,
        )
        .await;
    let status = remote.run(&["auth", "status"]).await;
    let logout = remote.run(&["auth", "logout", "env:vps"]).await;
    let again = remote.run(&["auth", "logout", "env:vps"]).await;
    let after = remote.run(&["auth", "status"]).await;

    ok(&password);
    assert_eq!(stdout(&password), "env:vps: senha guardada.\n");
    ok(&from_file);
    assert_eq!(stdout(&from_file), "env:app: chave privada guardada.\n");
    ok(&from_stdin);
    ok(&status);
    let shown = stdout(&status);
    assert!(
        shown.contains("env:app       chave privada guardada\n"),
        "{shown}"
    );
    assert!(
        shown.contains("env:srv       chave privada guardada\n"),
        "{shown}"
    );
    assert!(shown.contains("env:vps       senha guardada\n"), "{shown}");
    for secret in ["senha-do-teste-2", "chave-do-teste"] {
        assert!(!shown.contains(secret));
        for entry in fs::read_dir(remote.cli.instance()).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap_or_default();
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "{secret} ficou em claro na instância"
            );
        }
    }
    ok(&logout);
    assert_eq!(stdout(&logout), "env:vps: credencial removida.\n");
    ok(&again);
    assert_eq!(stdout(&again), "env:vps: nenhuma credencial guardada.\n");
    assert!(!stdout(&after).contains("env:vps"), "{}", stdout(&after));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_for_an_environment_that_is_not_declared_or_with_a_bad_key_is_a_usage_error() {
    let remote = Remote::new();
    write(
        &remote.instance_file(),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "ana@vps" } } }),
    );
    let not_a_key = remote.cli.dir.path().join("nao-e-chave");
    fs::write(&not_a_key, "isto não é uma chave\n").unwrap();

    let undeclared = remote
        .run_with_stdin(&["auth", "login", "env:outro"], "senha\n")
        .await;
    let logout = remote.run(&["auth", "logout", "env:outro"]).await;
    let invalid = remote.run(&["auth", "login", "env:a.b"]).await;
    let empty = remote
        .run_with_stdin(&["auth", "login", "env:vps"], "\n")
        .await;
    let bad_key = remote
        .run(&[
            "auth",
            "login",
            "env:vps",
            "--private-key",
            not_a_key.to_str().unwrap(),
        ])
        .await;
    let provider_key = remote
        .run(&["auth", "login", "anthropic", "--private-key", "-"])
        .await;

    for ran in [
        &undeclared,
        &logout,
        &invalid,
        &empty,
        &bad_key,
        &provider_key,
    ] {
        usage(ran);
    }
    assert!(
        stderr(&undeclared).contains("não há ambiente `outro`"),
        "{}",
        stderr(&undeclared)
    );
    assert!(
        stderr(&invalid).contains("use só letras, dígitos, `_` e `-`"),
        "{}",
        stderr(&invalid)
    );
    assert!(
        stderr(&empty).contains("a senha está vazia"),
        "{}",
        stderr(&empty)
    );
    assert!(
        stderr(&bad_key).contains("não é uma chave privada"),
        "{}",
        stderr(&bad_key)
    );
    assert!(
        stderr(&provider_key).contains("o --private-key só vale num env:<nome>"),
        "{}",
        stderr(&provider_key)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_exits_with_2_on_a_missing_field_or_a_bad_duration_and_warns_on_wsl() {
    let remote = Remote::new();
    write(
        &remote.instance_file(),
        &json!({ "environments": { "vps": { "kind": "ssh" } } }),
    );
    let missing = remote.run(&["settings", "check"]).await;
    write(
        &remote.instance_file(),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "vps",
                                             "connection_persist": "dez minutos" } } }),
    );
    let duration = remote.run(&["settings", "check"]).await;
    write(
        &remote.instance_file(),
        &json!({ "environments": { "win": { "kind": "wsl" },
                                   "vps": { "kind": "ssh", "destination": "vps",
                                            "env": { "T": "${FALTA}" } } } }),
    );
    let wsl = remote.run(&["settings", "check"]).await;
    let file = remote.instance_file().display().to_string();

    usage(&missing);
    assert_eq!(
        stderr(&missing),
        format!(
            "erro: a setting `environments.vps.destination` em {file} não vale: falta o destino \
             SSH, obrigatório num ambiente `ssh`\n"
        )
    );
    usage(&duration);
    assert!(
        stderr(&duration).contains("`environments.vps.connection_persist`"),
        "{}",
        stderr(&duration)
    );
    ok(&wsl);
    let warned = stderr(&wsl);
    assert!(
        warned.contains(
            "aviso: o ambiente `win` é do tipo `wsl`, que só vale com o Trama no Windows\n"
        ),
        "{warned}"
    );
    assert!(
        warned.contains("aviso: o `${FALTA}` da variável `T` do ambiente `vps`"),
        "{warned}"
    );
}
