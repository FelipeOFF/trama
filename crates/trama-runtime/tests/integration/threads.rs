//! As threads que já existem pela API do runtime: o workspace de um diretório sem criar outro, a
//! última thread do checkout, a lista do workspace com o status e o transcript.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{api_error, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, marker, text_blocks};
use trama_core::{Role, ThreadId, ThreadStatus};
use trama_runtime::Prompt;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

async fn answered(env: &Env, prompt: &str) -> ThreadId {
    let handle = env.start(prompt).await;
    let thread = handle.thread();
    finish(handle).await;
    thread
}

fn archive(env: &Env, thread: ThreadId) {
    let mut other = env.other_connection();
    let version = other.thread(thread).unwrap().mutation_version;
    other.set_archived(thread, true, version).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_directory_outside_every_workspace_is_not_turned_into_one() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;

    let found = env.runtime.existing_workspace(env.project()).await.unwrap();

    assert_eq!(found, None);
    assert!(!marker(&env.project()).exists());
    assert_eq!(env.other_connection().list_workspaces().unwrap(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_inside_a_workspace_finds_the_checkout_that_contains_it() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let inside = env.project().join("src");
    std::fs::create_dir(&inside).unwrap();

    let found = env
        .runtime
        .existing_workspace(inside)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(found.workspace.id, opened.opened.workspace.id);
    assert_eq!(found.checkout.id, opened.opened.checkout.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_thread_of_a_checkout_is_the_one_prompted_most_recently_and_not_archived() {
    let server = TestServer::start().await;
    for text in ["Um", "Dois", "Três", "Outro"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let older = answered(&env, "Um").await;
    env.clock.advance(1_000);
    let newer = answered(&env, "Dois").await;
    env.clock.advance(1_000);
    finish(
        env.runtime
            .prompt_thread(older, Prompt::text("Três"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let elsewhere = env.dir.path().join("outro");
    std::fs::create_dir(&elsewhere).unwrap();
    let other = env.runtime.open_workspace(elsewhere).await.unwrap();
    env.clock.advance(1_000);
    finish(
        env.runtime
            .start_thread(other.opened.checkout.id, Prompt::text("Outro"))
            .await
            .unwrap(),
    )
    .await;
    let checkout = env
        .runtime
        .existing_workspace(env.project())
        .await
        .unwrap()
        .unwrap()
        .checkout;

    let last = env.runtime.last_thread(&checkout).await.unwrap();
    archive(&env, older);
    let after_archiving = env.runtime.last_thread(&checkout).await.unwrap();
    archive(&env, newer);
    let none_left = env.runtime.last_thread(&checkout).await.unwrap();

    assert_eq!(last.map(|thread| thread.id), Some(older));
    assert_eq!(after_archiving.map(|thread| thread.id), Some(newer));
    assert_eq!(none_left, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_threads_of_a_workspace_come_newest_first_with_their_status() {
    let server = TestServer::start().await;
    server.reply(answer("Um"));
    server.reply(api_error(401, "authentication_error", "invalid x-api-key"));
    server.reply(answer("Três"));
    let env = Env::new(&server).await;
    let idle = answered(&env, "Um").await;
    env.clock.advance(1_000);
    let failed = answered(&env, "Dois").await;
    env.clock.advance(1_000);
    let archived = answered(&env, "Três").await;
    archive(&env, archived);
    let workspace = env
        .runtime
        .existing_workspace(env.project())
        .await
        .unwrap()
        .unwrap()
        .workspace
        .id;

    let threads = env.runtime.threads(workspace).await.unwrap();

    let listed: Vec<_> = threads
        .iter()
        .map(|summary| (summary.thread.id, summary.status))
        .collect();
    assert_eq!(
        listed,
        [(failed, ThreadStatus::Failed), (idle, ThreadStatus::Idle)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transcript_of_a_thread_has_its_turns_in_order() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));
    let env = Env::new(&server).await;
    let thread = answered(&env, "Oi").await;
    finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("De novo"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    let transcript = env.runtime.transcript(thread).await.unwrap();

    assert_eq!(transcript.thread.id, thread);
    let texts: Vec<_> = transcript
        .turns
        .iter()
        .flat_map(|record| common::conversation(&record.messages))
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        texts,
        [
            (Role::User, text_blocks("Oi")),
            (Role::Assistant, text_blocks("Primeira")),
            (Role::User, text_blocks("De novo")),
            (Role::Assistant, text_blocks("Segunda")),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_checkout_of_a_thread_is_the_one_it_works_in() {
    let server = TestServer::start().await;
    server.reply(answer("Feito"));
    let env = Env::new(&server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let thread = answered(&env, "Oi").await;

    let checkout = env.runtime.thread_checkout(thread).await.unwrap();

    assert_eq!(checkout.id, opened.opened.checkout.id);
    assert_eq!(checkout.root, opened.opened.checkout.root);
}
