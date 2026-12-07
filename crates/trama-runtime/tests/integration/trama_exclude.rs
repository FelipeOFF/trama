//! The setting `git.ignore_trama_dir` (L154): the Trama puts `/.trama/` in the `.git/info/exclude`
//! of the thread's checkout, so git ignores the folder without a change to the repository's
//! `.gitignore`, and takes its line out when the setting goes back to `false`, leaving the
//! person's own lines alone.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use serde_json::json;
use trama_runtime::Prompt;

use crate::isolation::{Scene, done, git, repository};

#[tokio::test(flavor = "multi_thread")]
async fn the_setting_puts_the_trama_folder_in_the_exclude_file_and_takes_it_out_again() {
    let scene = Scene::new(json!({"git": {"ignore_trama_dir": true}})).await;
    let project = scene.project();
    repository(&project);
    let exclude = project.join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(&exclude, "# mine\n*.log\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    assert!(
        git(&project, &["status", "--porcelain"]).contains(".trama/"),
        "git sees the folder before the setting applies"
    );

    runtime.exclude_trama_dir(thread).await.unwrap();
    runtime.exclude_trama_dir(thread).await.unwrap();

    let text = fs::read_to_string(&exclude).unwrap();
    assert!(text.starts_with("# mine\n*.log\n"), "{text}");
    assert_eq!(text.matches("/.trama/").count(), 1, "{text}");
    assert!(!git(&project, &["status", "--porcelain"]).contains(".trama/"));

    fs::write(
        runtime.instance().settings(),
        json!({"git": {"ignore_trama_dir": false}}).to_string(),
    )
    .unwrap();
    runtime.exclude_trama_dir(thread).await.unwrap();

    assert_eq!(fs::read_to_string(&exclude).unwrap(), "# mine\n*.log\n");
    assert!(git(&project, &["status", "--porcelain"]).contains(".trama/"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_own_line_stays_when_the_setting_is_off() {
    let scene = Scene::new(json!({"git": {"ignore_trama_dir": true}})).await;
    let project = scene.project();
    repository(&project);
    let exclude = project.join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(&exclude, "/.trama/\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    let runtime = &scene.env.runtime;
    runtime.exclude_trama_dir(thread).await.unwrap();
    let text = fs::read_to_string(&exclude).unwrap();
    let (person, managed) = text.split_once("# Added by Trama").unwrap();
    let mark = managed.lines().next().unwrap();
    let edited = format!("{person}# Added by Trama{mark}\n*.log\n");
    fs::write(&exclude, &edited).unwrap();
    fs::write(runtime.instance().settings(), "{}").unwrap();

    runtime.exclude_trama_dir(thread).await.unwrap();

    assert_eq!(fs::read_to_string(&exclude).unwrap(), edited);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_outside_git_is_left_alone() {
    let scene = Scene::new(json!({"git": {"ignore_trama_dir": true}})).await;
    let project = scene.project();
    fs::create_dir_all(&project).unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    scene.env.runtime.exclude_trama_dir(thread).await.unwrap();

    assert!(!project.join(".git").exists());
}
