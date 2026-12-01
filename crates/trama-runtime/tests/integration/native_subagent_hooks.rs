//! The `SubagentStart` and `SubagentStop` hooks of the native subagents (#188, L110), with the
//! Claude Code semantics: the matcher is the child's profile id; the `additionalContext` of the
//! `SubagentStart` reaches the child's context before its first prompt; and the `SubagentStop`,
//! which takes the place of the `Stop` in the child, gets the `last_assistant_message`, and a
//! `decision: "block"` keeps the child working with the `reason` as its next instruction.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{ContentBlock, HookEvent, HookNoticeKind, ThreadId, TurnState};
use trama_runtime::Prompt;

use crate::common::server::is_title_request;
use crate::common::xprotect;
use crate::common::{finish, wait_until};
use crate::isolation::{done, tool_call};
use crate::native_subagents::{
    CHILD_ANSWER, answer, has_report, is_child, reports, requests, scene, spawn, spawn_result,
};

/// A hook `command` that runs the bash script with this body.
fn command(scratch: &TempDir, name: &str, body: &str) -> Value {
    let path = scratch.path().join(name);
    fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    json!({ "type": "command", "command": xprotect::bash(&path) })
}

/// The script line that appends the hook's input to `file`, one JSON per line.
fn append_input(file: &Path) -> String {
    format!("{{ cat; echo; }} >> '{}'", file.display())
}

/// Every input a hook appended to `file`; none when the hook never ran.
fn inputs(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The texts of the request's messages, in order.
fn texts(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect()
}

/// The requests the children made, in the order they came.
fn child_requests(scene: &crate::isolation::Scene) -> Vec<Value> {
    scene
        .server
        .side_requests()
        .into_iter()
        .filter(is_child)
        .map(|request| request.json())
        .collect()
}

/// Spawns one `worker` child with this prompt, waits for its report and gives back the parent
/// and the child.
async fn delegate(scene: &crate::isolation::Scene, prompt: &str) -> (ThreadId, ThreadId) {
    scene
        .server
        .reply(spawn(&json!({ "prompt": prompt, "title": "Audit" })));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("delegate the audit")).await;
    let child = spawn_result(&requests(scene)[1])["thread_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    reports(scene, parent).await;
    (parent, child)
}

#[tokio::test(flavor = "multi_thread")]
async fn subagent_start_fires_for_the_childs_profile_and_its_context_precedes_the_first_prompt() {
    let scratch = tempfile::tempdir().unwrap();
    let started: PathBuf = scratch.path().join("started.jsonl");
    let scouted = scratch.path().join("scouted.jsonl");
    let context = r#"{"hookSpecificOutput":{"hookEventName":"SubagentStart","additionalContext":"Use the staging database."}}"#;
    let settings = json!({ "hooks": { "SubagentStart": [
        { "matcher": "worker", "hooks": [command(
            &scratch,
            "start.sh",
            &format!("{}\necho '{context}'", append_input(&started)),
        ), command(&scratch, "same-context.sh", &format!("echo '{context}'"))] },
        { "matcher": "scout", "hooks": [command(&scratch, "scout.sh", &append_input(&scouted))] },
    ] } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;

    let (parent, child) = delegate(&scene, "Audit the retry handling.").await;

    let fired = inputs(&started);
    assert_eq!(fired.len(), 1, "only the child fires, once: {fired:?}");
    let input = &fired[0];
    assert_eq!(input["hook_event_name"], "SubagentStart");
    assert_eq!(input["agent_id"], child.to_string());
    assert_eq!(input["agent_type"], "worker");
    assert_eq!(input["session_id"], child.to_string());
    assert_ne!(input["session_id"], parent.to_string());
    assert!(
        input["transcript_path"]
            .as_str()
            .unwrap()
            .ends_with(&format!("{child}.jsonl")),
        "the child's hooks point at its own transcript (L118)"
    );
    assert_eq!(input["trama_parent_session_id"], parent.to_string());
    assert!(
        inputs(&scouted).is_empty(),
        "the scout matcher does not match a worker"
    );

    let first = texts(&child_requests(&scene)[0]);
    assert_eq!(
        first
            .join("\n")
            .matches("Use the staging database.")
            .count(),
        1
    );
    let hook = first
        .iter()
        .position(|text| {
            text.contains("SubagentStart hook additional context: Use the staging database.")
        })
        .unwrap_or_else(|| panic!("the context reaches the child: {first:?}"));
    let prompt = first
        .iter()
        .position(|text| text.contains("Audit the retry handling."))
        .unwrap();
    assert!(
        hook < prompt,
        "the context comes before the prompt: {first:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn resuming_a_native_child_fires_start_without_duplicating_its_context() {
    let scratch = tempfile::tempdir().unwrap();
    let started = scratch.path().join("started.jsonl");
    let context = r#"{"hookSpecificOutput":{"hookEventName":"SubagentStart","additionalContext":"Check the request logs."}}"#;
    let settings = json!({ "hooks": { "SubagentStart": [
        { "matcher": "worker", "hooks": [command(
            &scratch,
            "start.sh",
            &format!("{}\necho '{context}'", append_input(&started)),
        )] },
    ] } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    let (parent, child) = delegate(&scene, "Audit the retry handling.").await;
    scene.server.reply(tool_call(
        "send_agent_message",
        &json!({ "recipient": child.to_string(), "message": "Now review the timeouts." }),
    ));
    scene.server.reply(done());
    let runtime = &scene.env.runtime;
    let handle = runtime
        .prompt_thread(parent, Prompt::text("Delegate the follow-up."))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    let next = wait_until("the child resuming for the follow-up", async || {
        child_requests(&scene).into_iter().nth(1)
    })
    .await;

    let fired = inputs(&started);
    assert_eq!(fired.len(), 2, "one start per activation: {fired:?}");
    assert!(
        fired
            .iter()
            .all(|input| input["agent_id"] == child.to_string())
    );
    let request = texts(&next).join("\n");
    assert!(request.contains("Now review the timeouts."));
    assert_eq!(request.matches("Check the request logs.").count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_child_fires_session_start_whose_context_precedes_the_subagent_starts() {
    let scratch = tempfile::tempdir().unwrap();
    let started = scratch.path().join("started.jsonl");
    let session = r#"{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"Session rules."}}"#;
    let start = r#"{"hookSpecificOutput":{"hookEventName":"SubagentStart","additionalContext":"Subagent rules."}}"#;
    let settings = json!({ "hooks": {
        "SessionStart": [{ "hooks": [command(
            &scratch,
            "session.sh",
            &format!("{}\necho '{session}'", append_input(&started)),
        )] }],
        "SubagentStart": [{ "hooks": [command(
            &scratch,
            "start.sh",
            &format!("{}\necho '{start}'", append_input(&started)),
        )] }],
    } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;

    let (parent, child) = delegate(&scene, "Audit the retry handling.").await;

    let fired: Vec<Value> = inputs(&started)
        .into_iter()
        .filter(|input| input["session_id"] == child.to_string())
        .collect();
    let child_events: Vec<_> = fired
        .iter()
        .map(|input| input["hook_event_name"].as_str().unwrap())
        .collect();
    assert_eq!(child_events, ["SessionStart", "SubagentStart"]);
    assert_eq!(fired[0]["source"], "startup");
    assert_eq!(fired[0]["trama_parent_session_id"], parent.to_string());
    let first = texts(&child_requests(&scene)[0]).join("\n");
    let session_at = first
        .find("Session rules.")
        .expect("the SessionStart context");
    let start_at = first
        .find("Subagent rules.")
        .expect("the SubagentStart context");
    let prompt_at = first.find("Audit the retry handling.").unwrap();
    assert!(
        session_at < start_at && start_at < prompt_at,
        "SessionStart, then SubagentStart, then the prompt: {first}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_of_the_person_to_the_child_fires_subagent_start_again() {
    let scratch = tempfile::tempdir().unwrap();
    let started = scratch.path().join("started.jsonl");
    let context = r#"{"hookSpecificOutput":{"hookEventName":"SubagentStart","additionalContext":"Check the request logs."}}"#;
    let settings = json!({ "hooks": { "SubagentStart": [
        { "hooks": [command(
            &scratch,
            "start.sh",
            &format!("{}\necho '{context}'", append_input(&started)),
        )] },
    ] } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    let (_, child) = delegate(&scene, "Audit the retry handling.").await;

    let handle = scene
        .env
        .runtime
        .prompt_thread(child, Prompt::text("Now look at the timeouts."))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    assert_eq!(
        inputs(&started).len(),
        2,
        "every new turn of the child fires SubagentStart (L117)"
    );
    let next = texts(&child_requests(&scene)[1]).join("\n");
    assert!(next.contains("Now look at the timeouts."));
    assert_eq!(
        next.matches("Check the request logs.").count(),
        1,
        "the context does not repeat"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_childs_prompt_and_session_end_hooks_get_its_session_and_parent() {
    let scratch = tempfile::tempdir().unwrap();
    let submitted = scratch.path().join("submitted.jsonl");
    let ended = scratch.path().join("ended.jsonl");
    let settings = json!({ "hooks": {
        "UserPromptSubmit": [{ "hooks": [command(&scratch, "submit.sh", &append_input(&submitted))] }],
        "SessionEnd": [{ "hooks": [command(&scratch, "end.sh", &append_input(&ended))] }],
    } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    let (parent, child) = delegate(&scene, "Audit the retry handling.").await;
    let runtime = &scene.env.runtime;
    let handle = runtime
        .prompt_thread(child, Prompt::text("Check timeouts too."))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    runtime.close().await;

    for (file, count) in [(&submitted, 2), (&ended, 1)] {
        let child_inputs: Vec<_> = inputs(file)
            .into_iter()
            .filter(|input| input["session_id"] == child.to_string())
            .collect();
        assert_eq!(child_inputs.len(), count, "{file:?}");
        for input in child_inputs {
            assert_eq!(input["trama_parent_session_id"], parent.to_string());
            assert!(
                input["transcript_path"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!("{child}.jsonl"))
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn subagent_start_exit_two_warns_without_stopping_the_child() {
    let scratch = tempfile::tempdir().unwrap();
    let settings = json!({ "hooks": { "SubagentStart": [
        { "hooks": [command(
            &scratch,
            "start.sh",
            r#"echo '{"continue":false,"stopReason":"Do not start."}'; echo 'Start warning' >&2; exit 2"#,
        )] },
    ] } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    let (_, child) = delegate(&scene, "Audit the retry handling.").await;
    let transcript = scene.env.runtime.transcript(child).await.unwrap();
    let notices: Vec<_> = transcript.turns[0]
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Hook(notice) if notice.event == HookEvent::SubagentStart => Some(notice),
            _ => None,
        })
        .collect();
    assert!(notices.iter().any(|notice| {
        notice.kind == HookNoticeKind::Message && notice.text == "Start warning"
    }));
    assert!(
        notices
            .iter()
            .all(|notice| notice.kind != HookNoticeKind::Stopped)
    );
    assert!(matches!(
        transcript.turns[0].turn.state,
        TurnState::Completed { .. }
    ));
    assert!(
        !texts(&child_requests(&scene)[0])
            .join("\n")
            .contains("Start warning")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn subagent_stop_gets_the_last_message_and_a_block_keeps_the_child_working() {
    let scratch = tempfile::tempdir().unwrap();
    let stopped = scratch.path().join("stopped.jsonl");
    let scouted = scratch.path().join("scouted.jsonl");
    let stops = scratch.path().join("stops.jsonl");
    let once = scratch.path().join("blocked-once");
    let release = scratch.path().join("release");
    let block = r#"{"decision":"block","reason":"Also check the timeouts."}"#;
    let settings = json!({ "hooks": {
        "SubagentStop": [
            { "matcher": "worker", "hooks": [command(
                &scratch,
                "subagent-stop.sh",
                &format!(
                    "{}\nif [ ! -e '{once}' ]; then\n  touch '{once}'\n  while [ ! -e '{release}' ]; do sleep 0.05; done\n  echo '{block}'\nfi",
                    append_input(&stopped),
                    once = once.display(),
                    release = release.display(),
                ),
            )] },
            { "matcher": "scout", "hooks": [command(&scratch, "scout.sh", &append_input(&scouted))] },
        ],
        "Stop": [{ "hooks": [command(&scratch, "stop.sh", &append_input(&stops))] }],
    } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;

    let final_answer = "The timeouts back off too.";
    let (parent, child) = tokio::join!(delegate(&scene, "Audit the retry handling."), async {
        wait_until("the child reaching its first SubagentStop", async || {
            once.is_file().then_some(())
        })
        .await;
        scene.server.side(
            |request| is_title_request(request) || is_child(request) || has_report(request),
            answer(final_answer),
        );
        fs::write(release, "").unwrap();
    })
    .0;

    let fired = inputs(&stopped);
    assert_eq!(
        fired.len(),
        2,
        "the block made the child answer once more: {fired:?}"
    );
    assert!(
        inputs(&scouted).is_empty(),
        "the stop matcher checks the profile"
    );
    for (input, (active, message)) in fired
        .iter()
        .zip([(false, CHILD_ANSWER), (true, final_answer)])
    {
        assert_eq!(input["hook_event_name"], "SubagentStop");
        assert_eq!(input["agent_id"], child.to_string());
        assert_eq!(input["agent_type"], "worker");
        assert_eq!(input["last_assistant_message"], message);
        assert_eq!(input["stop_hook_active"], active);
        assert_eq!(input["agent_transcript_path"], input["transcript_path"]);
        assert_eq!(input["session_id"], child.to_string());
        assert_eq!(input["trama_parent_session_id"], parent.to_string());
        assert!(
            input["agent_transcript_path"]
                .as_str()
                .unwrap()
                .ends_with(&format!("{child}.jsonl"))
        );
    }
    let asked = child_requests(&scene);
    assert_eq!(asked.len(), 2);
    let next = texts(&asked[1]);
    assert_eq!(
        next.last().map(String::as_str),
        Some("SubagentStop hook feedback:\nAlso check the timeouts.")
    );

    let stopped_parent = inputs(&stops);
    assert!(
        stopped_parent
            .iter()
            .all(|input| input.get("trama_parent_session_id").is_none()),
        "a thread that is not a subagent has no parent field: {stopped_parent:?}"
    );
    let sessions: Vec<Value> = stopped_parent
        .into_iter()
        .map(|input| input["session_id"].clone())
        .collect();
    assert!(
        sessions
            .iter()
            .all(|session| *session == parent.to_string()),
        "the Stop fires only in the parent, the child fires the SubagentStop: {sessions:?}"
    );
    assert!(!sessions.is_empty());
    let report = reports(&scene, parent).await;
    assert_eq!(
        report.len(),
        1,
        "one report, after the child stopped: {report:?}"
    );
    assert!(report[0].contains("status=\"completed\""));
    assert!(report[0].contains(final_answer));
    assert!(!report[0].contains(CHILD_ANSWER));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_while_subagent_stop_runs_closes_the_child_turn_as_cancelled() {
    let scratch = tempfile::tempdir().unwrap();
    let block = scratch.path().join("block");
    let running = scratch.path().join("running");
    let settings = json!({ "hooks": { "SubagentStop": [
        { "hooks": [command(
            &scratch,
            "stop.sh",
            &format!(
                "if [ -f '{}' ]; then touch '{}'; while :; do sleep 1; done; fi",
                block.display(),
                running.display(),
            ),
        )] },
    ] } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    let (_, child) = delegate(&scene, "Audit the retry handling.").await;
    fs::write(block, "").unwrap();
    let handle = scene
        .env
        .runtime
        .prompt_thread(child, Prompt::text("Also check the timeouts."))
        .await
        .unwrap()
        .started()
        .unwrap();
    wait_until("the child running SubagentStop", async || {
        running.is_file().then_some(())
    })
    .await;
    handle.cancel();
    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(child_requests(&scene).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_while_stop_runs_keeps_a_completed_reply_outside_native_children() {
    let scratch = tempfile::tempdir().unwrap();
    let block = scratch.path().join("block");
    let running = scratch.path().join("running");
    let settings = json!({ "hooks": { "Stop": [
        { "hooks": [command(
            &scratch,
            "stop.sh",
            &format!(
                "if [ -f '{}' ]; then touch '{}'; while :; do sleep 1; done; fi",
                block.display(),
                running.display(),
            ),
        )] },
    ] } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    fs::write(&block, "").unwrap();
    scene.server.reply(done());
    let checkout = scene.checkout().await;
    let handle = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("Say it is ready."))
        .await
        .unwrap();
    wait_until("the thread running Stop", async || {
        running.is_file().then_some(())
    })
    .await;
    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "a reply that completed before the cancel stays completed (L123): {:?}",
        outcome.turn.state
    );
}
