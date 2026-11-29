//! The requests of a runtime of its own in the app (#138): the CLI that runs alone tells the open
//! app the requests that wait for the person, whether the app was open already or opens while they
//! wait, the app answers them, and only the first answer, from either process, counts.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, PATIENCE, Reply, TestServer, heard, next, tool_use_block, wait_until};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use trama_core::ThreadId;
use trama_runtime::ipc::Server;
use trama_runtime::{
    ConfirmationPrompt, ElicitationAnswer, InstanceEvent, ModelSpec, PermissionAnswer,
    PersonRequest, Prompt, Runtime, TurnEvent, TurnHandle,
};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

fn tool_round(name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    )
}

/// The CLI's runtime, alone, with a thread that edits the isolated copy and asks to merge it.
async fn cli(server: &TestServer) -> Env {
    let env = Env::with(server, |options| options.with_requests_to_app(true)).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    fs::write(env.project().join("a.txt"), "one\n").unwrap();
    server.reply(tool_round(
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
    ));
    server.reply(tool_round("merge_checkout", &json!({})));
    server.reply(answer("Done."));
    env
}

/// The app on the CLI's instance: a runtime that keeps the requests open and owns the socket.
async fn app(env: &Env, server: &TestServer) -> (Runtime, Server) {
    let runtime = env
        .other_runtime(server, |options| options.with_open_requests(true))
        .await;
    let socket = Server::start(runtime.clone()).unwrap().unwrap();
    (runtime, socket)
}

/// Reads the turn until the merge asks, and keeps the question, as the CLI asking in the terminal.
async fn asked(handle: &mut TurnHandle) -> ConfirmationPrompt {
    loop {
        if let TurnEvent::Confirmation(prompt) =
            next(handle).await.expect("the turn ended without asking")
        {
            return prompt;
        }
    }
}

async fn opened(events: &mut broadcast::Receiver<InstanceEvent>, thread: ThreadId) {
    heard(events, |event| {
        matches!(event, InstanceEvent::RequestOpened { thread: asking, .. } if *asking == thread)
    })
    .await;
}

async fn closed(events: &mut broadcast::Receiver<InstanceEvent>, thread: ThreadId) {
    heard(events, |event| {
        matches!(event, InstanceEvent::RequestClosed { thread: asking, .. } if *asking == thread)
    })
    .await;
}

/// The app's confirmation of the thread, the only request open there.
fn in_app(app: &Runtime, thread: ThreadId) -> ConfirmationPrompt {
    let open = app.open_requests(thread);
    let [open] = open.as_slice() else {
        panic!("one request waits in the app: {open:?}");
    };
    let PersonRequest::Confirmation(prompt) = &open.request else {
        panic!("the merge asks for a confirmation: {open:?}");
    };
    prompt.clone()
}

/// Reads the rest of the turn, without asking anything, and gives what the original folder has.
async fn merged(env: &Env, mut handle: TurnHandle) -> String {
    while next(&mut handle).await.is_some() {}
    handle.outcome().await.unwrap();
    fs::read_to_string(env.project().join("a.txt")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_shows_in_the_app_that_opens_while_it_waits_and_takes_the_apps_answer() {
    let server = TestServer::start().await;
    let env = cli(&server).await;
    let mut handle = env.start("Change and merge").await;
    let thread = handle.thread();
    let question = asked(&mut handle).await;

    let (app, _socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    if app.open_requests(thread).is_empty() {
        opened(&mut events, thread).await;
    }
    assert_eq!(in_app(&app, thread).tool(), "merge_checkout");
    assert!(in_app(&app, thread).answer(true));

    wait_until("the CLI's question took the app's answer", async || {
        (!question.is_pending()).then_some(())
    })
    .await;
    closed(&mut events, thread).await;
    assert!(app.open_requests(thread).is_empty());
    assert_eq!(merged(&env, handle).await, "two\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_app_open_the_first_answer_wins_and_closes_the_request_in_the_app() {
    let server = TestServer::start().await;
    let env = cli(&server).await;
    let (app, _socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    let mut handle = env.start("Change and merge").await;
    let thread = handle.thread();
    let question = asked(&mut handle).await;
    opened(&mut events, thread).await;
    let late = in_app(&app, thread);

    assert!(question.answer(false));
    // The app answers at the same time, before or after it hears that the CLI answered.
    let _ = late.answer(true);

    closed(&mut events, thread).await;
    assert!(app.open_requests(thread).is_empty());
    assert_eq!(merged(&env, handle).await, "one\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_cli_drops_closes_in_the_app_and_comes_back_when_the_app_reopens() {
    let server = TestServer::start().await;
    let env = cli(&server).await;
    let mut handle = env.start("Change and merge").await;
    let thread = handle.thread();
    let question = asked(&mut handle).await;
    let (app, socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    if app.open_requests(thread).is_empty() {
        opened(&mut events, thread).await;
    }

    // The app closes and opens again while the question waits.
    drop(socket);
    closed(&mut events, thread).await;
    assert!(app.open_requests(thread).is_empty());
    let _socket = Server::start(app.clone()).unwrap().unwrap();
    opened(&mut events, thread).await;
    assert_eq!(in_app(&app, thread).tool(), "merge_checkout");

    drop(question);
    closed(&mut events, thread).await;
    assert!(app.open_requests(thread).is_empty());
    assert_eq!(merged(&env, handle).await, "one\n");
}

fn agent_turn() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
}

fn agent_asking() -> Script {
    agent_turn()
        .request(
            json!(7),
            "session/request_permission",
            json!({
                "sessionId": "sess-1",
                "title": "Run cargo test?",
                "options": [
                    {"optionId": "allow-once", "name": "Allow Once", "kind": "allow_once"},
                    {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
                ],
            }),
        )
        .response(json!(7))
        .request(
            json!(8),
            "elicitation/create",
            json!({
                "sessionId": "sess-1", "mode": "form", "message": "Which branch?",
                "requestedSchema": {
                    "type": "object", "required": ["branch"],
                    "properties": {"branch": {"type": "string"}},
                },
            }),
        )
        .response(json!(8))
        .request(
            json!(9),
            "elicitation/create",
            json!({
                "sessionId": "sess-1", "mode": "url", "message": "Open the page?",
                "url": "https://example.test/", "elicitationId": "page",
            }),
        )
        .response(json!(9))
        .idle("sess-1", "end_turn")
}

fn answer_permission(prompt: &trama_runtime::PermissionPrompt) {
    assert_eq!(prompt.request().title, "Run cargo test?");
    assert!(matches!(
        prompt.answer(PermissionAnswer::Selected("unknown".to_owned())),
        Err(trama_runtime::ReplyError::UnknownOption { .. })
    ));
    assert!(prompt.is_pending());
    let ready = std::sync::Barrier::new(2);
    let answers = std::thread::scope(|scope| {
        let submit = || {
            ready.wait();
            prompt.answer(PermissionAnswer::Selected("allow-once".to_owned()))
        };
        let first = scope.spawn(submit);
        let second = scope.spawn(submit);
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(answers.iter().filter(|answer| answer.is_ok()).count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agents_permission_request_and_question_take_the_apps_answers() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([agent_asking()]);
    let env =
        Env::with_agent_and(&server, &fake, |options| options.with_requests_to_app(true)).await;
    let (app, _socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    let opened_in = env.runtime.open_workspace(env.project()).await.unwrap();
    let mut handle = env
        .runtime
        .start_thread(
            opened_in.opened.checkout.id,
            Prompt::text("Hi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    let mut held = Vec::new();

    for _ in 0..3 {
        loop {
            let event = next(&mut handle)
                .await
                .expect("the turn ended without asking");
            if matches!(event, TurnEvent::Permission(_) | TurnEvent::Elicitation(_)) {
                held.push(event);
                break;
            }
        }
        opened(&mut events, thread).await;
        let open = app.open_requests(thread);
        let [open] = open.as_slice() else {
            panic!("one request waits in the app: {open:?}");
        };
        match &open.request {
            PersonRequest::Permission(prompt) => answer_permission(prompt),
            PersonRequest::Elicitation(prompt) if prompt.request().message == "Which branch?" => {
                let receipt = prompt.answer_receipt().unwrap();
                prompt
                    .answer(ElicitationAnswer::Accept(Some(
                        json!({"branch": "main"}).as_object().unwrap().clone(),
                    )))
                    .unwrap();
                assert!(
                    tokio::time::timeout(PATIENCE, receipt.accepted())
                        .await
                        .unwrap()
                );
            }
            PersonRequest::Elicitation(prompt) => {
                assert_eq!(prompt.request().message, "Open the page?");
                let receipt = prompt.answer_receipt().unwrap();
                let Some(TurnEvent::Elicitation(terminal)) = held.last() else {
                    panic!("the terminal should have the same question");
                };
                terminal.answer(ElicitationAnswer::Decline).unwrap();
                let _ = prompt.answer(ElicitationAnswer::Accept(None));
                assert!(
                    !tokio::time::timeout(PATIENCE, receipt.accepted())
                        .await
                        .unwrap()
                );
            }
            other => panic!("expected the agent's request: {other:?}"),
        }
        closed(&mut events, thread).await;
    }
    while next(&mut handle).await.is_some() {}
    handle.outcome().await.unwrap();

    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
    let question = fake.answers(&json!(8));
    assert_eq!(question.len(), 1, "{question:?}");
    assert_eq!(question[0]["action"], "accept", "{question:?}");
    assert_eq!(fake.answers(&json!(9)), [json!({"action": "decline"})]);
    drop(held);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_servers_question_takes_the_apps_answer() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| options.with_requests_to_app(true)).await;
    let fake = FakeServer::new().tool_replying(
        "pergunta",
        json!({"elicit": {
            "mode": "form",
            "message": "Qual o seu nome?",
            "requestedSchema": {
                "type": "object",
                "properties": {"nome": {"type": "string"}},
                "required": ["nome"],
            },
        }}),
    );
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": fake.entry()}}}),
    );
    server.reply(tool_round(
        "invoke_mcp_tool",
        &json!({"tool_id": "fake__pergunta", "arguments": {}}),
    ));
    server.reply(answer("Pronto."));
    let (app, _socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    let mut handle = env.start("Pergunte").await;
    let thread = handle.thread();
    let question = loop {
        if let TurnEvent::McpElicitation(prompt) = next(&mut handle)
            .await
            .expect("the turn ended without asking")
        {
            break prompt;
        }
    };

    opened(&mut events, thread).await;
    let open = app.open_requests(thread);
    let [open] = open.as_slice() else {
        panic!("one request waits in the app: {open:?}");
    };
    let PersonRequest::McpElicitation(prompt) = &open.request else {
        panic!("expected the server's question: {open:?}");
    };
    assert_eq!(prompt.message(), "Qual o seu nome?");
    assert!(prompt.answer(ElicitationAnswer::Accept(Some(
        json!({"nome": "Bia"}).as_object().unwrap().clone(),
    ))));
    closed(&mut events, thread).await;
    while next(&mut handle).await.is_some() {}
    handle.outcome().await.unwrap();

    assert!(!question.is_pending());
    let elicitations = fake.elicitations();
    assert_eq!(elicitations.len(), 1, "{elicitations:?}");
    assert_eq!(
        elicitations[0]["answer"],
        json!({"action": "accept", "content": {"nome": "Bia"}})
    );
}

/// Leaves the request to the app, as the CLI that cannot ask does (#180): the wait ends with
/// whether the app heard it.
fn left_to_app(env: &Env, question: ConfirmationPrompt) -> tokio::task::JoinHandle<Option<bool>> {
    let runtime = env.runtime.clone();
    tokio::spawn(async move {
        let mut heard = None;
        runtime
            .wait_for_app(TurnEvent::Confirmation(question), |open| heard = Some(open))
            .await;
        heard
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_app_open_a_request_left_to_it_waits_for_its_answer() {
    let server = TestServer::start().await;
    let env = cli(&server).await;
    let (app, _socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    let mut handle = env.start("Change and merge").await;
    let thread = handle.thread();
    let question = asked(&mut handle).await;
    let (sent, heard) = tokio::sync::oneshot::channel();
    let runtime = env.runtime.clone();
    let waiting = tokio::spawn(async move {
        runtime
            .wait_for_app(TurnEvent::Confirmation(question), |open| {
                let _ = sent.send(open);
            })
            .await;
    });
    opened(&mut events, thread).await;
    assert!(
        tokio::time::timeout(PATIENCE, heard)
            .await
            .unwrap()
            .unwrap()
    );
    assert!(!waiting.is_finished());

    assert!(in_app(&app, thread).answer(true));

    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("the wait ends with the app's answer")
        .unwrap();
    closed(&mut events, thread).await;
    assert_eq!(merged(&env, handle).await, "two\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_app_a_request_left_to_it_is_cancelled() {
    let server = TestServer::start().await;
    let env = cli(&server).await;
    let mut handle = env.start("Change and merge").await;
    let question = asked(&mut handle).await;

    let heard = tokio::time::timeout(PATIENCE, left_to_app(&env, question))
        .await
        .expect("no app answers, so the wait ends")
        .unwrap();

    assert_eq!(heard, Some(false));
    assert_eq!(merged(&env, handle).await, "one\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_left_to_the_app_is_cancelled_when_the_app_closes() {
    let server = TestServer::start().await;
    let env = cli(&server).await;
    let (app, socket) = app(&env, &server).await;
    let mut events = app.subscribe();
    let mut handle = env.start("Change and merge").await;
    let thread = handle.thread();
    let question = asked(&mut handle).await;
    opened(&mut events, thread).await;

    drop(socket);
    closed(&mut events, thread).await;
    let _reopened = Server::start(app.clone()).unwrap().unwrap();
    // Even a CLI that has not yet started waiting should see the original delivery and
    // cancellation, instead of waiting again on the replacement app.
    let waiting = left_to_app(&env, question);

    let heard = tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("the app closed, so the wait ends")
        .unwrap();
    assert_eq!(heard, Some(true));
    assert_eq!(merged(&env, handle).await, "one\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runtime_that_does_not_tell_the_app_cancels_a_request_left_to_it() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    fs::write(env.project().join("a.txt"), "one\n").unwrap();
    server.reply(tool_round(
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
    ));
    server.reply(tool_round("merge_checkout", &json!({})));
    server.reply(answer("Done."));
    let mut handle = env.start("Change and merge").await;
    let question = asked(&mut handle).await;

    let heard = tokio::time::timeout(PATIENCE, left_to_app(&env, question))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(heard, Some(false));
    assert_eq!(merged(&env, handle).await, "one\n");
    // An event that is not a request ends the wait without telling anything.
    env.runtime
        .wait_for_app(TurnEvent::Resumed, |_| panic!("the event is no request"))
        .await;
}
