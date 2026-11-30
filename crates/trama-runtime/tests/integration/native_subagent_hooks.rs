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
use trama_core::ThreadId;
use trama_runtime::Prompt;

use crate::common::xprotect;
use crate::isolation::done;
use crate::native_subagents::{
    CHILD_ANSWER, answer, is_child, reports, requests, scene, spawn, spawn_result,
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
        )] },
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
        inputs(&scouted).is_empty(),
        "the scout matcher does not match a worker"
    );

    let first = texts(&child_requests(&scene)[0]);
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
async fn subagent_stop_gets_the_last_message_and_a_block_keeps_the_child_working() {
    let scratch = tempfile::tempdir().unwrap();
    let stopped = scratch.path().join("stopped.jsonl");
    let stops = scratch.path().join("stops.jsonl");
    let once = scratch.path().join("blocked-once");
    let block = r#"{"decision":"block","reason":"Also check the timeouts."}"#;
    let settings = json!({ "hooks": {
        "SubagentStop": [{ "matcher": "worker", "hooks": [command(
            &scratch,
            "subagent-stop.sh",
            &format!(
                "{}\nif [ ! -e '{once}' ]; then touch '{once}'; echo '{block}'; fi",
                append_input(&stopped),
                once = once.display(),
            ),
        )] }],
        "Stop": [{ "hooks": [command(&scratch, "stop.sh", &append_input(&stops))] }],
    } });
    let scene = scene(settings, answer(CHILD_ANSWER)).await;

    let (parent, child) = delegate(&scene, "Audit the retry handling.").await;

    let fired = inputs(&stopped);
    assert_eq!(
        fired.len(),
        2,
        "the block made the child answer once more: {fired:?}"
    );
    for (input, active) in fired.iter().zip([false, true]) {
        assert_eq!(input["hook_event_name"], "SubagentStop");
        assert_eq!(input["agent_id"], child.to_string());
        assert_eq!(input["agent_type"], "worker");
        assert_eq!(input["last_assistant_message"], CHILD_ANSWER);
        assert_eq!(input["stop_hook_active"], active);
        assert_eq!(input["agent_transcript_path"], input["transcript_path"]);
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

    let sessions: Vec<Value> = inputs(&stops)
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
}
