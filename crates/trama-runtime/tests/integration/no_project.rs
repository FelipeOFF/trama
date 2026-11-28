//! The thread without a project (#155, L42): it runs in a folder of its own inside the instance,
//! with no git and no project, and the rest works as in any thread.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, text_blocks};
use trama_core::{ContentBlock, Role, StopReason, ThreadStatus, TurnState};
use trama_runtime::{CheckoutMode, InstanceEvent, Prompt, RuntimeError};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_without_a_project_lives_in_a_folder_of_the_instance_without_git() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let thread = env.runtime.create_thread_without_project().await.unwrap();

    let checkout = env.runtime.thread_checkout(thread.id).await.unwrap();
    let folder = env
        .instance()
        .join("threads")
        .join(thread.id.to_string())
        .canonicalize()
        .unwrap();
    assert_eq!(checkout.root, folder);
    assert!(folder.is_dir());
    assert!(!folder.join(".git").exists());
    assert_eq!(checkout.git_common_dir, None);
    assert_eq!(env.runtime.thread_project(thread.id).await.unwrap(), None);
    assert_eq!(thread.title, None);
    assert_eq!(
        events.recv().await.unwrap(),
        InstanceEvent::ThreadCreated {
            thread: thread.id,
            workspace: thread.workspace_id,
        }
    );
    assert_eq!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_private_checkout_cannot_host_another_root_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env.runtime.create_thread_without_project().await.unwrap();

    for mode in [CheckoutMode::Local, CheckoutMode::Isolated] {
        let result = env
            .runtime
            .start_thread(thread.checkout_id, Prompt::text("Hi").with_checkout(mode))
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Db(trama_db::DbError::PrivateThreadCheckout { checkout }))
                if checkout == thread.checkout_id.to_string()
        ));
    }

    let listed = env.runtime.instance_threads().await.unwrap();
    assert_eq!(listed.threads.len(), 1);
    assert_eq!(listed.threads[0].thread, thread);
    assert!(
        env.runtime
            .transcript(thread.id)
            .await
            .unwrap()
            .turns
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_keeps_threads_without_a_project_apart_from_the_projects() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let in_project = env.start("Hi").await;
    let project_thread = in_project.thread();
    finish(in_project).await;

    let loose = env.runtime.create_thread_without_project().await.unwrap();

    let listed = env.runtime.instance_threads().await.unwrap();
    let projects: Vec<_> = listed
        .projects
        .iter()
        .map(|project| {
            let threads: Vec<_> = project.threads.iter().map(|s| s.thread.id).collect();
            (project.workspace.name.clone(), threads)
        })
        .collect();
    assert_eq!(projects, [("projeto".to_owned(), vec![project_thread])]);
    let threads: Vec<_> = listed
        .threads
        .iter()
        .map(|summary| (summary.thread.id, summary.status))
        .collect();
    assert_eq!(threads, [(loose.id, ThreadStatus::Idle)]);
    let workspaces: Vec<_> = env
        .runtime
        .workspaces()
        .await
        .unwrap()
        .into_iter()
        .map(|workspace| workspace.name)
        .collect();
    assert_eq!(workspaces, ["projeto"]);
    let project = env.runtime.thread_project(project_thread).await.unwrap();
    assert_eq!(
        project.map(|workspace| workspace.name).as_deref(),
        Some("projeto")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_runs_in_a_thread_without_a_project() {
    let server = TestServer::start().await;
    server.reply(answer("Hello there."));
    let env = Env::new(&server).await;
    let thread = env.runtime.create_thread_without_project().await.unwrap();

    let handle = env
        .runtime
        .prompt_thread(thread.id, Prompt::text("Hi"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let transcript = env.runtime.transcript(thread.id).await.unwrap();
    let folder = env.runtime.thread_checkout(thread.id).await.unwrap().root;
    let notice = transcript.turns[0]
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains(&format!("works in the checkout at {}.", folder.display())))
        });
    assert!(notice, "the agent hears where the thread works");
    let messages: Vec<_> = common::conversation(&transcript.turns[0].messages)
        .into_iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text_blocks("Hi")),
            (Role::Assistant, text_blocks("Hello there.")),
        ]
    );
    let listed = env.runtime.instance_threads().await.unwrap();
    assert_eq!(listed.threads.len(), 1);
    assert_eq!(listed.threads[0].status, ThreadStatus::Idle);
    assert!(listed.threads[0].unread);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_without_a_project_refuses_an_isolated_checkout() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env.runtime.create_thread_without_project().await.unwrap();

    let refused = env.runtime.isolate_thread(thread.id).await.unwrap_err();

    assert!(
        matches!(refused, RuntimeError::WithoutProject { thread: refused } if refused == thread.id),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "thread {} has no project, so it has no checkout to isolate or merge",
            thread.id
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_without_a_project_refuses_merge_and_create_merge_skill() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env.runtime.create_thread_without_project().await.unwrap();

    let merge = env.runtime.land(thread.id, None).await.unwrap_err();
    let create = env.runtime.create_merge_skill(thread.id).await.unwrap_err();
    let skills = env.runtime.merge_skills(thread.id).await.unwrap_err();

    for refused in [merge, create, skills] {
        assert!(
            matches!(refused, RuntimeError::WithoutProject { thread: refused } if refused == thread.id),
            "{refused:?}"
        );
    }
    let listed = env.runtime.instance_threads().await.unwrap();
    assert_eq!(listed.threads.len(), 1, "no land fork is left behind");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_of_a_thread_without_a_project_works_in_a_copy_of_its_folder() {
    let server = TestServer::start().await;
    server.reply(answer("Noted"));
    let env = Env::new(&server).await;
    let origin = env.runtime.create_thread_without_project().await.unwrap();
    let handle = env
        .runtime
        .prompt_thread(origin.id, Prompt::text("Take notes"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    let folder = env.runtime.thread_checkout(origin.id).await.unwrap().root;
    std::fs::create_dir_all(folder.join("notes/.hidden")).unwrap();
    std::fs::write(folder.join("notes/today.md"), "draft\n").unwrap();
    std::fs::write(folder.join("notes/.hidden/key"), "k\n").unwrap();
    std::os::unix::fs::symlink("today.md", folder.join("notes/latest.md")).unwrap();

    let fork = env.runtime.fork_thread(origin.id, None).await.unwrap();

    let copy = env.runtime.thread_checkout(fork.id).await.unwrap().root;
    let expected = env
        .instance()
        .join("threads")
        .join(fork.id.to_string())
        .canonicalize()
        .unwrap();
    assert_eq!(copy, expected);
    assert_ne!(fork.workspace_id, origin.workspace_id);
    assert_eq!(env.runtime.thread_project(fork.id).await.unwrap(), None);
    assert_eq!(
        std::fs::read_to_string(copy.join("notes/today.md")).unwrap(),
        "draft\n"
    );
    assert_eq!(
        std::fs::read_to_string(copy.join("notes/.hidden/key")).unwrap(),
        "k\n"
    );
    assert_eq!(
        std::fs::read_link(copy.join("notes/latest.md")).unwrap(),
        std::path::Path::new("today.md")
    );
    std::fs::write(copy.join("notes/today.md"), "the fork's\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("notes/today.md")).unwrap(),
        "draft\n"
    );
    assert_eq!(
        env.runtime.transcript(fork.id).await.unwrap().turns.len(),
        1
    );
    let listed = env.runtime.instance_threads().await.unwrap();
    assert!(
        listed
            .threads
            .iter()
            .any(|listed| listed.thread.id == fork.id),
        "the fork shows in the Threads section"
    );
    // The fork's own folder opens as its checkout, not as the origin's.
    let reopened = env.runtime.thread_checkout(origin.id).await.unwrap();
    assert_eq!(reopened.root, folder);
}
