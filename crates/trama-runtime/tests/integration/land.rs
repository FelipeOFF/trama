//! The Merge button's land thread (#153, L06, L16, L23): it finds the land skills by
//! `metadata.trama-action: land`, falls back on the skill Trama ships, opens a fork of kind `land`
//! that runs the skill, and keeps the `<land-result>` block the skill ends with on the thread the
//! fork came from, with its merge indicator. The git work runs against a remote in a temporary
//! folder, without network.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use tokio::sync::Notify;
use trama_core::{LandOutcome, LandReport, LandResult, MergeIndicator, ThreadId};
use trama_db::{DbError, ForkKind};
use trama_runtime::{
    BUILTIN_LAND_SKILL, CREATE_MERGE_SKILL_PROMPT, Prompt, Runtime, RuntimeError, ThreadSummary,
};

use crate::common::anthropic::{message_end, message_start, text_block};
use crate::common::{Ending, Piece, Reply, finish, wait_until};
use crate::isolation::{Scene, done, editing, git, repository, tool_call};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_3", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

async fn summary(runtime: &Runtime, thread: ThreadId) -> ThreadSummary {
    let listed = runtime.instance_threads().await.unwrap();
    listed
        .projects
        .into_iter()
        .flat_map(|project| project.threads)
        .chain(listed.threads)
        .find(|summary| summary.thread.id == thread)
        .expect("the thread is listed")
}

/// The results the thread shows, once it has `count` of them.
async fn results(runtime: &Runtime, thread: ThreadId, count: usize) -> Vec<LandResult> {
    wait_until("the land result reaching the thread", async || {
        let results = runtime.land_results(thread).await.unwrap();
        (results.len() >= count).then_some(results)
    })
    .await
}

/// A bare repository in the test's folder, as the project's `origin`, with its `main` pushed.
fn remote(scene: &Scene, project: &Path) -> std::path::PathBuf {
    let remote = fs::canonicalize(scene.env.dir.path())
        .unwrap()
        .join("remote.git");
    fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(project, &["branch", "-M", "main"]);
    git(
        project,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(project, &["push", "-q", "origin", "main"]);
    remote
}

fn skill(project: &Path, folder: &str, text: &str) {
    let dir = project.join(".trama/skills").join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), text).unwrap();
}

/// The texts the model got in the conversation requests.
fn sent(scene: &Scene) -> String {
    scene
        .server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/messages")
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect()
}

/// Stands in for the forge merging the proposed branch after CI.
fn merge_review(remote: &Path) -> String {
    let parent = remote.parent().unwrap();
    git(
        parent,
        &[
            "clone",
            "-q",
            "-b",
            "main",
            remote.to_str().unwrap(),
            "forge",
        ],
    );
    let checkout = parent.join("forge");
    git(&checkout, &["fetch", "-q", "origin", "review"]);
    git(
        &checkout,
        &["merge", "-q", "--no-ff", "-m", "Merge review", "FETCH_HEAD"],
    );
    git(&checkout, &["push", "-q", "origin", "main"]);
    git(remote, &["rev-parse", "main"]).trim().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn merge_runs_the_built_in_skill_in_a_land_fork_that_pushes_and_reports_to_its_parent() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let remote = remote(&scene, &project);
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("change a.txt")).await;
    assert!(
        scene
            .env
            .runtime
            .merge_skills(origin)
            .await
            .unwrap()
            .is_empty()
    );

    let push = "git add a.txt && git commit -q -m 'Land a.txt' && git push -q origin HEAD:review";
    scene
        .server
        .reply(tool_call("terminal", &json!({ "command": push })));
    let ci = Arc::new(Notify::new());
    let mut verify = tool_call(
        "terminal",
        &json!({ "command": "git ls-remote origin main" }),
    );
    verify.body.insert(0, Piece::Wait(Arc::clone(&ci)));
    scene.server.reply(verify);
    let landed = scene.env.runtime.land(origin, None).await.unwrap();
    let fork = landed.thread;
    assert!(landed.prompt.contains(BUILTIN_LAND_SKILL));

    wait_until("the proposed branch reaching the remote", async || {
        remote.join("refs/heads/review").is_file().then_some(())
    })
    .await;
    assert_eq!(git(&remote, &["show", "main:a.txt"]), "um\n");
    assert!(
        scene
            .env
            .runtime
            .land_results(origin)
            .await
            .unwrap()
            .is_empty()
    );

    let commit = merge_review(&remote);
    scene.server.reply(answer(&format!(
        "Merged.\n\n<land-result outcome=\"landed\" target=\"main\" commit=\"{commit}\" \
         ci-status=\"passed\" />",
    )));
    ci.notify_one();
    finish(landed.sent.started().unwrap()).await;

    let results = results(&scene.env.runtime, origin, 1).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].land_thread, fork.id);
    assert_eq!(
        results[0].report,
        LandReport {
            outcome: LandOutcome::Landed,
            target: Some("main".to_owned()),
            commit: Some(commit),
            ci_status: Some("passed".to_owned()),
            reason: None,
        }
    );
    assert_eq!(
        summary(&scene.env.runtime, origin).await.merge,
        Some(MergeIndicator::Merged)
    );
    assert_eq!(
        scene.env.other_connection().fork_origin(fork.id).unwrap(),
        Some((origin, ForkKind::Land))
    );
    assert_eq!(
        git(&remote, &["log", "-1", "--format=%s", "main"]).trim(),
        "Merge review"
    );
    assert_eq!(git(&remote, &["show", "main:a.txt"]), "dois\n");
    let requests = sent(&scene);
    assert!(
        requests.contains(BUILTIN_LAND_SKILL),
        "the fork got the skill"
    );
    let checks = landed.prompt.find("gh pr checks --watch").unwrap();
    let merge = landed.prompt.find("gh pr merge").unwrap();
    assert!(checks < merge, "the skill waits for CI before merging");
    assert!(requests.contains("land-result"));
    assert!(
        scene
            .env
            .runtime
            .land_results(fork.id)
            .await
            .unwrap()
            .is_empty(),
        "the result goes to the parent, not the land thread"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_target_is_the_default_branch_of_the_remote_not_a_fixed_main() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let remote = fs::canonicalize(scene.env.dir.path())
        .unwrap()
        .join("remote.git");
    fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(project.as_path(), &["branch", "-M", "trunk"]);
    git(
        &project,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&project, &["push", "-q", "origin", "trunk"]);
    git(&project, &["remote", "set-head", "origin", "trunk"]);
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    scene.server.reply(done());

    let landed = scene.env.runtime.land(origin, None).await.unwrap();
    finish(landed.sent.started().unwrap()).await;

    assert!(
        landed
            .prompt
            .contains("With a remote, the target is the repository's main branch, `trunk`."),
        "{}",
        landed.prompt
    );
    assert!(!landed.prompt.contains("the target is `main`"));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_known_default_branch_the_agent_is_told_how_to_find_it() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    git(
        &scene.project(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    scene.server.reply(done());

    let landed = scene.env.runtime.land(origin, None).await.unwrap();
    finish(landed.sent.started().unwrap()).await;

    assert!(
        landed.prompt.contains(
            "With a remote, the target is the repository's main branch: the remote's default \
             branch, such as `main` or `master`"
        ),
        "{}",
        landed.prompt
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_skill_marked_land_is_found_and_runs_and_a_failure_shows_as_failed() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    let runtime = &scene.env.runtime;
    assert!(runtime.merge_skills(origin).await.unwrap().is_empty());
    skill(
        &project,
        "ship",
        "---\nname: ship\ndescription: Ships through the release train\nmetadata:\n  \
         trama-action: land\n---\nShip with the release train.\n",
    );
    skill(
        &project,
        "notes",
        "---\nname: notes\ndescription: Writes notes\n---\nWrite notes.\n",
    );
    let fallback = runtime.land(origin, None).await;
    assert!(matches!(fallback, Err(RuntimeError::MergeSkillsChanged)));
    let skills = runtime.merge_skills(origin).await.unwrap();
    assert_eq!(
        skills
            .iter()
            .map(|skill| (skill.name.as_str(), skill.description.as_str()))
            .collect::<Vec<_>>(),
        [("ship", "Ships through the release train")]
    );

    scene.server.reply(answer(
        "CI is red.\n<land-result outcome=\"failed\" target=\"main\" ci-status=\"failed\" />",
    ));
    let landed = scene
        .env
        .runtime
        .land(origin, Some("ship".to_owned()))
        .await
        .unwrap();
    finish(landed.sent.started().unwrap()).await;

    let results = results(&scene.env.runtime, origin, 1).await;
    assert_eq!(results[0].report.outcome, LandOutcome::Failed);
    assert_eq!(results[0].report.commit, None);
    assert_eq!(results[0].report.reason.as_deref(), Some("CI is red."));
    assert_eq!(
        summary(&scene.env.runtime, origin).await.merge,
        Some(MergeIndicator::Failed)
    );
    let requests = sent(&scene);
    assert!(requests.contains("Ship with the release train."));
    assert!(!requests.contains("Write notes."));
    assert!(
        requests.contains("Report `landed` only when the change"),
        "every land skill gets the rule of L60"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_without_the_land_role_cannot_run_as_merge() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    skill(&project, "notes", "---\nname: notes\n---\nWrite notes.\n");
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;

    let refused = scene
        .env
        .runtime
        .land(origin, Some("notes".to_owned()))
        .await;

    assert!(
        matches!(refused, Err(RuntimeError::MergeSkillNotFound { ref name }) if name == "notes"),
        "{refused:?}"
    );
    let listed = scene.env.runtime.instance_threads().await.unwrap();
    let count = listed
        .projects
        .iter()
        .flat_map(|project| &project.threads)
        .count();
    assert_eq!(count, 1, "no fork is left behind");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_project_skill_read_does_not_offer_the_built_in_fallback() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let broken = project.join(".trama/skills/broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("SKILL.md"), [0xff]).unwrap();
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    let runtime = &scene.env.runtime;
    assert!(matches!(
        runtime.merge_skills(origin).await,
        Err(RuntimeError::MergeSkillDiscovery)
    ));
    assert!(matches!(
        runtime.land(origin, None).await,
        Err(RuntimeError::MergeSkillDiscovery)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn land_without_git_accepts_a_timeline_merge_without_a_commit() {
    let scene = Scene::new(json!({"permissions": {"allow": ["merge_checkout"]}})).await;
    let file = scene.project().join("a.txt");
    fs::write(&file, "um\n").unwrap();
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(tool_call("merge_checkout", &json!({})));
    scene.server.reply(answer(
        "<land-result outcome=landed target='original folder' ci-status=none />",
    ));

    let runtime = &scene.env.runtime;
    let landed = runtime.land(origin, None).await.unwrap();
    finish(landed.sent.started().unwrap()).await;

    assert_eq!(fs::read_to_string(&file).unwrap(), "dois\n");
    let reported = results(runtime, origin, 1).await;
    assert_eq!(reported[0].report.outcome, LandOutcome::Landed);
    assert_eq!(reported[0].report.commit, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn merge_waits_for_the_parent_turn_to_finish() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene
        .server
        .reply(Reply::sse(message_start("msg_1", 12)).ending(Ending::Hang));
    let runtime = &scene.env.runtime;
    let handle = runtime
        .start_thread(scene.checkout().await, Prompt::text("start"))
        .await
        .unwrap();
    let refused = runtime.land(handle.thread(), None).await;
    handle.cancel();
    finish(handle).await;

    assert!(matches!(
        refused,
        Err(RuntimeError::Db(DbError::LandWhileRunning))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_landed_block_with_ci_still_pending_reaches_the_parent_as_a_failure() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    scene.server.reply(answer(
        "<land-result outcome=\"landed\" target=\"main\" commit=\"abc1234\" ci-status=\"pending\" />",
    ));

    let landed = scene.env.runtime.land(origin, None).await.unwrap();
    finish(landed.sent.started().unwrap()).await;

    let reported = results(&scene.env.runtime, origin, 1).await;
    assert_eq!(reported[0].report.outcome, LandOutcome::Failed);
    assert_eq!(
        reported[0].report.reason.as_deref(),
        Some("Reported as landed while CI is pending.")
    );
    assert_eq!(
        summary(&scene.env.runtime, origin).await.merge,
        Some(MergeIndicator::Failed)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_land_turn_without_the_block_leaves_no_result() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    scene.server.reply(answer(
        "An example would be:\n```xml\n<land-result outcome=\"landed\" />\n```\n\nI could not finish.",
    ));
    let landed = scene.env.runtime.land(origin, None).await.unwrap();
    finish(landed.sent.started().unwrap()).await;
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .prompt_thread(origin, Prompt::text("next"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    assert!(
        scene
            .env
            .runtime
            .land_results(origin)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(summary(&scene.env.runtime, origin).await.merge, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn create_merge_skill_opens_a_fork_that_asks_how_the_skill_should_work() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    scene.server.reply(answer("How should it work?"));

    let created = scene.env.runtime.create_merge_skill(origin).await.unwrap();
    assert_eq!(created.prompt, CREATE_MERGE_SKILL_PROMPT);
    finish(created.sent.started().unwrap()).await;

    assert_eq!(
        scene
            .env
            .other_connection()
            .fork_origin(created.thread.id)
            .unwrap(),
        Some((origin, ForkKind::MergeSkill))
    );
    // A merge thread offers no Start Review (L48), as the reference's `can_start_review_or_land`.
    assert!(
        !scene
            .env
            .runtime
            .can_start_review(created.thread.id)
            .await
            .unwrap()
    );
    let requests = sent(&scene);
    assert!(requests.contains("Help me create a merge skill for this project."));
    assert!(CREATE_MERGE_SKILL_PROMPT.contains("trama-action: land"));
    assert!(CREATE_MERGE_SKILL_PROMPT.contains("install only the skill files"));
}
