//! A versão de cada arquivo de settings que a thread aceitou (I69 do grill do M4b): a thread grava
//! uma versão por arquivo, a seguinte toma o lugar da anterior do mesmo arquivo, a versão barrada
//! fica ao lado da aceita até a thread aceitar outra, e apagar a thread leva as versões junto.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::path::PathBuf;

use common::env;
use serde_json::{Value, json};
use trama_db::{AcceptedSettings, DbError};

fn version(source: &str, file: &str, settings: &Value) -> AcceptedSettings {
    AcceptedSettings {
        source: source.to_owned(),
        file: PathBuf::from(file),
        settings: settings.as_object().unwrap().clone(),
        barred: None,
    }
}

#[test]
fn a_version_takes_the_place_of_the_one_the_thread_had_of_the_same_file() {
    let mut env = env();
    let thread = env.thread();
    let instance = version(
        "instance",
        "/inst/settings.json",
        &json!({ "auto_resume": true }),
    );
    let local = version("claude_local", "/p/.claude/settings.local.json", &json!({}));
    let before = env.version(&thread);
    env.db
        .accept_settings(thread.id, &[instance, local.clone()], before)
        .unwrap();

    let hooks = json!({ "hooks": { "Stop": [] } });
    let changed = version("instance", "/inst/settings.json", &hooks);
    env.db
        .accept_settings(
            thread.id,
            std::slice::from_ref(&changed),
            env.version(&thread),
        )
        .unwrap();

    assert_eq!(
        env.db.accepted_settings(thread.id).unwrap(),
        [local, changed]
    );
    assert!(
        env.version(&thread) > before,
        "a versão da thread não avançou"
    );
    env.reopen();
    assert_eq!(env.db.accepted_settings(thread.id).unwrap().len(), 2);
}

#[test]
fn deleting_the_thread_takes_its_versions_along() {
    let mut env = env();
    let thread = env.thread();
    let instance = version("instance", "/inst/settings.json", &json!({}));
    env.db
        .accept_settings(thread.id, &[instance], env.version(&thread))
        .unwrap();

    env.db.delete_thread(thread.id).unwrap();

    let gone = env.db.accepted_settings(thread.id);
    assert!(matches!(gone, Err(DbError::NotFound { .. })), "{gone:?}");
}

#[test]
fn a_barred_version_stays_beside_the_accepted_one_until_the_thread_accepts_another() {
    let mut env = env();
    let thread = env.thread();
    let accepted = version("workspace", "/p/.trama/settings.json", &json!({}));
    env.db
        .accept_settings(
            thread.id,
            std::slice::from_ref(&accepted),
            env.version(&thread),
        )
        .unwrap();
    let off = json!({ "disableAllHooks": true });

    env.db
        .bar_settings(
            thread.id,
            "workspace",
            &accepted.file,
            off.as_object().unwrap(),
            env.version(&thread),
        )
        .unwrap();

    let [read] =
        <[AcceptedSettings; 1]>::try_from(env.db.accepted_settings(thread.id).unwrap()).unwrap();
    assert_eq!(read.settings, accepted.settings);
    assert_eq!(read.barred.as_ref(), off.as_object());
    let passed = version("workspace", "/p/.trama/settings.json", &off);
    env.db
        .accept_settings(
            thread.id,
            std::slice::from_ref(&passed),
            env.version(&thread),
        )
        .unwrap();
    assert_eq!(env.db.accepted_settings(thread.id).unwrap(), [passed]);
}
