//! The count of active nested threads of a folded parent (B7 of #164), as the reference's
//! `thread-active-child-counts` and `collect_hidden_descendant_activity`: the running threads
//! below it, at any depth, without the archived ones and the hidden kinds.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Modifiers, TestAppContext};
use trama_app::sidebar::{REREAD_INTERVAL, active_children_label, active_descendants};
use trama_app::sidebar_data::{Marks, SidebarData, ThreadRow, Times};
use trama_app::thread_list::{SubthreadFilter, SubthreadVisibility};
use trama_core::{CheckoutId, MutationVersion, ThreadId, ThreadStatus, Timestamp};
use trama_runtime::{ChildKind, Progress, Prompt, Sent};

use crate::common::{Env, answer, bounds, held, shows, until};

fn row(parent: Option<ThreadId>, kind: Option<ChildKind>, status: ThreadStatus) -> ThreadRow {
    ThreadRow {
        id: ThreadId::new(),
        checkout_id: CheckoutId::new(),
        title: "A thread".to_owned(),
        status,
        mutation_version: MutationVersion::INITIAL,
        waiting_on: None,
        unread: false,
        parent,
        depth: usize::from(parent.is_some()),
        has_children: false,
        marks: Marks::default(),
        without_project: true,
        kind,
        times: Times {
            created: Timestamp::from_millis(0),
            last_prompted: None,
            last_response: None,
        },
        tags: Vec::new(),
        background_terminals: 0,
        progress: Progress::Started,
    }
}

#[test]
fn the_count_takes_every_running_thread_below_but_not_the_hidden_kinds() {
    let running = ThreadStatus::Running;
    let parent = row(None, None, ThreadStatus::Idle);
    let fork = row(Some(parent.id), Some(ChildKind::Plain), ThreadStatus::Idle);
    let grandchild = row(Some(fork.id), Some(ChildKind::Subagent), running);
    let review = row(Some(parent.id), Some(ChildKind::Review), running);
    let below_review = row(Some(review.id), Some(ChildKind::Plain), running);
    let mut queued = row(
        Some(parent.id),
        Some(ChildKind::Subagent),
        ThreadStatus::Idle,
    );
    queued.progress = Progress::Queued;
    let done = row(
        Some(parent.id),
        Some(ChildKind::Subagent),
        ThreadStatus::Failed,
    );
    // An archived child hides what runs below it, as in the reference.
    let archived = row(Some(parent.id), Some(ChildKind::Plain), ThreadStatus::Idle);
    let below_archived = row(Some(archived.id), Some(ChildKind::Plain), running);
    let id = parent.id;
    let data = SidebarData {
        threads: vec![
            parent,
            fork,
            grandchild,
            review,
            below_review,
            queued,
            done,
            below_archived,
        ],
        archived: vec![archived],
        ..SidebarData::default()
    };

    let all = SubthreadVisibility::default();
    assert_eq!(active_descendants(&data, all, id), 4);
    let without_reviews = all.with(SubthreadFilter::Reviews, false);
    assert_eq!(active_descendants(&data, without_reviews, id), 2);
    let without_subagents = all.with(SubthreadFilter::Subagents, false);
    assert_eq!(active_descendants(&data, without_subagents, id), 2);
}

#[test]
fn the_sidebar_count_does_not_count_the_parent_through_a_cycle() {
    let mut parent = row(None, Some(ChildKind::Plain), ThreadStatus::Running);
    let child = row(
        Some(parent.id),
        Some(ChildKind::Plain),
        ThreadStatus::Running,
    );
    parent.parent = Some(child.id);
    let parent_id = parent.id;
    let data = SidebarData {
        threads: vec![parent, child],
        ..SidebarData::default()
    };

    assert_eq!(
        active_descendants(&data, SubthreadVisibility::default(), parent_id),
        1
    );
}

#[test]
fn the_count_reads_as_in_the_reference() {
    assert_eq!(active_children_label(false, 1), "1 active nested thread");
    assert_eq!(active_children_label(false, 2), "2 active nested threads");
    assert_eq!(
        active_children_label(true, 1),
        "Thread running and 1 active nested thread"
    );
    assert_eq!(
        active_children_label(true, 3),
        "Thread running and 3 active nested threads"
    );
}

fn fork(env: &Env, parent: ThreadId) -> ThreadId {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.fork_thread(parent, None).await.unwrap().id }),
        )
        .unwrap()
}

#[gpui::test]
fn a_folded_parent_counts_the_nested_threads_that_are_running(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let parent = env.answered("Plan the work");
    let child = fork(&env, parent);
    let grandchild = fork(&env, child);
    let (reply, release) = held("Done.");
    env.server.reply(reply);
    let runtime = env.runtime().clone();
    let sent = env
        .tokio
        .block_on(env.host.spawn(async move {
            runtime
                .prompt_thread(grandchild, Prompt::text("Dig in"))
                .await
                .unwrap()
        }))
        .unwrap();
    let Sent::Started(handle) = sent else {
        panic!("the prompt did not open a turn");
    };
    let (_window, cx) = env.open(cx);

    let counts = format!("thread-active-child-counts-{parent}-1");
    until(cx, |cx| shows(cx, counts.clone()));
    assert!(!shows(cx, format!("thread-{child}")));

    let chevron = bounds(cx, format!("thread-children-{parent}")).center();
    cx.simulate_click(chevron, Modifiers::none());
    until(cx, |cx| shows(cx, format!("thread-{child}")));
    assert!(
        !shows(cx, counts.clone()),
        "with the children shown, their rows tell it"
    );
    assert!(shows(cx, format!("thread-active-child-counts-{child}-1")));

    cx.simulate_click(chevron, Modifiers::none());
    until(cx, |cx| shows(cx, counts.clone()));
    release.notify_one();
    env.finish(handle);
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        !shows(cx, counts.clone())
    });
}
