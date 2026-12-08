#![cfg(test)]

//! O ambiente do login shell da pessoa, de onde sai o ambiente do agente (G06), contra um shell
//! falso.

use crate::common;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use common::within;
use common::xprotect::known_executable;
use tempfile::TempDir;
use trama_acp::login_shell_environment;

/// Um shell falso: grava os argumentos em `args`, escreve ruído como um `.zshrc` e roda o comando
/// num ambiente conhecido, como o login shell da pessoa montaria.
fn fake_shell(dir: &TempDir, body: &str) -> PathBuf {
    let path = dir.path().join("shell");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n{body}\n");
    known_executable(&path, &script);
    path
}

fn args(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("args"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// O que o próprio `sh` acrescenta ao ambiente, e que varia de um `sh` para outro.
const SH_BOOKKEEPING: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

#[tokio::test]
async fn the_environment_comes_from_a_login_interactive_shell_without_its_startup_noise() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(
        &dir,
        "echo 'Bem-vinda ao shell falso __TRAMA_LOGIN_SHELL_ENVIRONMENT__NOISE=garbage'\n\
         exec /usr/bin/env -i HOME=/home/pessoa PATH=/opt/pessoa/bin:/usr/bin:/bin \
         LANG=pt_BR.UTF-8 ANTHROPIC_API_KEY=sk-ant-teste 'NOTA=linha 1\nlinha 2=fim' \
         /bin/sh -c \"$4\"",
    );

    let mut environment = within(login_shell_environment(&shell)).await.unwrap();

    for key in SH_BOOKKEEPING {
        environment.remove(&OsString::from(key));
    }
    assert_eq!(
        environment,
        BTreeMap::from(
            [
                ("ANTHROPIC_API_KEY", "sk-ant-teste"),
                ("HOME", "/home/pessoa"),
                ("LANG", "pt_BR.UTF-8"),
                ("NOTA", "linha 1\nlinha 2=fim"),
                ("PATH", "/opt/pessoa/bin:/usr/bin:/bin"),
            ]
            .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        )
    );
    assert_eq!(args(dir.path())[..3], ["-l", "-i", "-c"]);
}

#[tokio::test]
async fn the_login_shell_starts_in_the_home_directory_before_running_startup_code() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(
        &dir,
        "export STARTUP_DIR=\"$(pwd -P)\"\nexec /bin/sh -c \"$4\"",
    );
    let home = PathBuf::from(std::env::var_os("HOME").unwrap())
        .canonicalize()
        .unwrap();

    let environment = within(login_shell_environment(&shell)).await.unwrap();

    assert_eq!(
        environment.get(std::ffi::OsStr::new("STARTUP_DIR")),
        Some(&home.into_os_string())
    );
}

#[tokio::test]
async fn a_login_shell_that_fails_is_reported_with_how_it_exited() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(&dir, "exit 7");

    let refused = within(login_shell_environment(&shell)).await.unwrap_err();

    assert_eq!(
        refused.to_string(),
        format!(
            "não deu para ler o ambiente do login shell `{}`: ele saiu com o código 7. Conserte \
             a inicialização do shell e abra o Trama de novo.",
            shell.display()
        )
    );
}

#[tokio::test]
async fn shell_parte_do_ambiente_minimo_e_agente_recebe_so_o_resultado_e_extras() {
    use common::{FakeAgent, Script};
    use trama_acp::{API_KEY_ENV, Agent};
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(&dir, "export DO_SHELL=sim\nexec /bin/sh -c \"$4\"");
    let environment = within(login_shell_environment(&shell)).await.unwrap();
    assert!(!environment.contains_key(&OsString::from("CARGO_MANIFEST_DIR")));
    assert_eq!(
        environment.get(&OsString::from("PATH")).unwrap(),
        "/usr/bin:/bin:/usr/sbin:/sbin"
    );
    assert!(environment.keys().all(|key| {
        [
            "HOME", "USER", "LOGNAME", "SHELL", "PATH", "TMPDIR", "DO_SHELL",
        ]
        .iter()
        .chain(SH_BOOKKEEPING.iter())
        .any(|allowed| key == allowed)
    }));
    let fake = FakeAgent::new(Script::new().handshake());
    let agent = within(Agent::start(
        fake.command()
            .envs(environment)
            .env("EXTRA", "sim")
            .env(API_KEY_ENV, "chave-falsa"),
    ))
    .await
    .unwrap();
    let launch = &fake.launched()[0];
    assert_eq!(launch.env.get("DO_SHELL").map(String::as_str), Some("sim"));
    assert_eq!(launch.env.get("EXTRA").map(String::as_str), Some("sim"));
    assert!(!launch.env.contains_key(API_KEY_ENV));
    assert!(!launch.env.contains_key("CARGO_MANIFEST_DIR"));
    drop(agent);
}
