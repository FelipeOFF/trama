//! The tags of the instance (#145, L27) through the runtime: create, rename, recolor and delete,
//! applied to threads and taken off, applied to the threads below one ("Apply Tag to
//! Subthreads"), and chosen by the model ("Auto-tag Thread").

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, heard as until};
use trama_core::{Purpose, TagColor, ThreadId};
use trama_runtime::{InstanceEvent, Runtime, RuntimeError};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// The reply of a side request with the JSON.
fn side(json: &serde_json::Value) -> Reply {
    Reply::sse(
        message_start("msg_s", 40)
            + &text_block(0, &[&json.to_string()])
            + &message_end("end_turn", 30),
    )
}

fn titled(title: &str) -> Reply {
    side(&serde_json::json!({ "title": title }))
}

async fn answered(env: &Env, server: &TestServer, prompt: &str) -> ThreadId {
    server.reply(answer("Done."));
    server.side_reply(titled(prompt));
    let (_, outcome) = finish(env.start(prompt).await).await;
    env.runtime.wait_titles().await;
    outcome.turn.thread_id
}

async fn names_of(runtime: &Runtime, thread: ThreadId) -> Vec<String> {
    let tags = runtime.thread_tags().await.unwrap();
    tags.of(thread)
        .iter()
        .map(|id| tags.tag(*id).unwrap().name.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tag_is_created_applied_removed_and_deleted_and_every_process_sees_it() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, "Fix the parser").await;
    let mut events = env.runtime.subscribe();

    let parser = env
        .runtime
        .create_tag("  Parser ", TagColor::Orange)
        .await
        .unwrap();
    assert_eq!(parser.name, "Parser");
    until(&mut events, |event| {
        matches!(event, InstanceEvent::TagsChanged)
    })
    .await;
    env.runtime
        .set_thread_tag(thread, parser.id, true)
        .await
        .unwrap();
    assert_eq!(
        until(&mut events, |event| matches!(
            event,
            InstanceEvent::ThreadChanged { .. }
        ))
        .await,
        InstanceEvent::ThreadChanged { thread }
    );

    let other = env.other_runtime(&server, |options| options).await;
    assert_eq!(names_of(&other, thread).await, ["Parser"]);
    let edited = env
        .runtime
        .update_tag(parser.id, "Parsing", TagColor::Blue)
        .await
        .unwrap();
    assert_eq!(edited.name, "Parsing");
    assert_eq!(edited.color, TagColor::Blue);
    assert_eq!(events.try_recv().unwrap(), InstanceEvent::TagsChanged);
    assert!(events.try_recv().is_err());
    let listed = other.thread_tags().await.unwrap();
    assert_eq!(listed.tags.len(), 1);
    assert_eq!(listed.tags[0].name, "Parsing");
    assert_eq!(listed.tags[0].color, TagColor::Blue);

    env.runtime
        .set_thread_tag(thread, parser.id, false)
        .await
        .unwrap();
    assert!(names_of(&env.runtime, thread).await.is_empty());
    env.runtime
        .set_thread_tag(thread, parser.id, true)
        .await
        .unwrap();
    env.runtime.delete_tag(parser.id).await.unwrap();
    let left = other.thread_tags().await.unwrap();
    assert!(left.tags.is_empty() && left.of(thread).is_empty());
    assert!(
        other.instance_threads().await.unwrap().projects[0]
            .threads
            .iter()
            .any(|summary| summary.thread.id == thread)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_must_be_given_and_belong_to_no_other_tag_in_any_case() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let docs = env
        .runtime
        .create_tag("Équipe", TagColor::Lime)
        .await
        .unwrap();
    let other = env
        .runtime
        .create_tag("Other", TagColor::Red)
        .await
        .unwrap();

    let taken = env.runtime.create_tag("équipe", TagColor::Red).await;
    let blank = env.runtime.create_tag("   ", TagColor::Red).await;
    let renamed = env
        .runtime
        .update_tag(other.id, " équipe ", TagColor::Blue)
        .await;

    for refused in [taken.map(|_| ()), blank.map(|_| ()), renamed.map(|_| ())] {
        let message = refused.unwrap_err().to_string();
        assert!(
            message == "Another tag already has this name."
                || message == "Enter a name for the tag.",
            "{message}"
        );
    }
    let kept = env
        .runtime
        .update_tag(docs.id, "équipe", TagColor::Lime)
        .await
        .unwrap();
    assert_eq!(kept.name, "équipe");
    assert_eq!(env.runtime.thread_tags().await.unwrap().tags.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_color_shortcut_keeps_its_own_tag_or_takes_the_one_named_after_the_color_or_makes_one() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;
    // A tag of the color with another name is not the shortcut's, and the color's name is taken by
    // a tag of another color: as the reference's `ensure_color_shortcut`, the shortcut makes
    // "Orange 2".
    env.runtime
        .create_tag("Orange one", TagColor::Orange)
        .await
        .unwrap();
    env.runtime
        .create_tag("Orange", TagColor::Purple)
        .await
        .unwrap();
    let pink = env
        .runtime
        .create_tag("Pink", TagColor::Pink)
        .await
        .unwrap();
    let mut events = env.runtime.subscribe();

    env.runtime
        .toggle_color_tag(thread, TagColor::Orange)
        .await
        .unwrap();
    assert_eq!(names_of(&env.runtime, thread).await, ["Orange 2"]);
    let made = env.runtime.thread_tags().await.unwrap().of(thread)[0];
    assert_eq!(
        env.runtime
            .thread_tags()
            .await
            .unwrap()
            .color_shortcut(TagColor::Orange),
        Some(made)
    );
    assert_eq!(events.try_recv().unwrap(), InstanceEvent::TagsChanged);
    assert_eq!(
        events.try_recv().unwrap(),
        InstanceEvent::ThreadChanged { thread }
    );
    assert!(events.try_recv().is_err());
    env.runtime
        .toggle_color_tag(thread, TagColor::Orange)
        .await
        .unwrap();
    assert!(names_of(&env.runtime, thread).await.is_empty());
    assert_eq!(
        events.try_recv().unwrap(),
        InstanceEvent::ThreadChanged { thread }
    );
    assert!(events.try_recv().is_err());

    // The shortcut follows its tag by id, through a rename and a new color.
    env.runtime
        .update_tag(made, "Urgent", TagColor::Red)
        .await
        .unwrap();
    env.runtime
        .toggle_color_tag(thread, TagColor::Orange)
        .await
        .unwrap();
    assert_eq!(names_of(&env.runtime, thread).await, ["Urgent"]);

    // A tag named after the color, in the color, becomes the shortcut's.
    env.runtime
        .toggle_color_tag(thread, TagColor::Pink)
        .await
        .unwrap();
    assert_eq!(names_of(&env.runtime, thread).await, ["Pink", "Urgent"]);
    let tags = env.runtime.thread_tags().await.unwrap();
    assert_eq!(tags.color_shortcut(TagColor::Pink), Some(pink.id));
    assert_eq!(tags.tags.len(), 4);

    // Deleting the shortcut's tag frees the color, which makes a tag again.
    env.runtime.delete_tag(made).await.unwrap();
    assert_eq!(
        env.runtime
            .thread_tags()
            .await
            .unwrap()
            .color_shortcut(TagColor::Orange),
        None
    );
    env.runtime
        .toggle_color_tag(thread, TagColor::Orange)
        .await
        .unwrap();
    assert_eq!(names_of(&env.runtime, thread).await, ["Pink", "Orange 2"]);

    assert!(
        env.runtime
            .toggle_color_tag(ThreadId::new(), TagColor::Gray)
            .await
            .is_err()
    );
    assert!(
        env.runtime
            .thread_tags()
            .await
            .unwrap()
            .tags
            .iter()
            .all(|tag| tag.color != TagColor::Gray)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn toggling_a_tag_publishes_one_thread_change_and_ignores_a_deleted_tag() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;
    let tag = env
        .runtime
        .create_tag("Parser", TagColor::Orange)
        .await
        .unwrap();
    let mut events = env.runtime.subscribe();

    for expected in [vec![tag.id], vec![]] {
        env.runtime.toggle_thread_tag(thread, tag.id).await.unwrap();
        assert_eq!(
            env.runtime.thread_tags().await.unwrap().of(thread),
            expected
        );
        assert_eq!(
            events.try_recv().unwrap(),
            InstanceEvent::ThreadChanged { thread }
        );
        assert!(events.try_recv().is_err());
    }

    env.runtime.delete_tag(tag.id).await.unwrap();
    assert_eq!(events.try_recv().unwrap(), InstanceEvent::TagsChanged);
    env.runtime.toggle_thread_tag(thread, tag.id).await.unwrap();
    assert!(
        env.runtime
            .thread_tags()
            .await
            .unwrap()
            .of(thread)
            .is_empty()
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn apply_tags_to_subthreads_gives_every_thread_below_the_tags_of_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let parent = answered(&env, &server, "Fix the parser").await;
    let child = env.runtime.fork_thread(parent, None).await.unwrap().id;
    let grandchild = env.runtime.fork_thread(child, None).await.unwrap().id;
    let parser = env
        .runtime
        .create_tag("Parser", TagColor::Orange)
        .await
        .unwrap();
    let urgent = env
        .runtime
        .create_tag("Urgent", TagColor::Red)
        .await
        .unwrap();
    for tag in [parser.id, urgent.id] {
        env.runtime.set_thread_tag(parent, tag, true).await.unwrap();
    }
    env.runtime
        .set_thread_tag(child, urgent.id, true)
        .await
        .unwrap();

    let changed = env.runtime.apply_tags_to_subthreads(parent).await.unwrap();

    assert_eq!(changed.len(), 2, "{changed:?}");
    for thread in [parent, child, grandchild] {
        assert_eq!(names_of(&env.runtime, thread).await, ["Parser", "Urgent"]);
    }
    assert!(
        env.runtime
            .apply_tags_to_subthreads(parent)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_tag_applies_one_tag_and_reuses_the_one_whose_name_matches() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, "Fix the parser").await;
    let parser = env
        .runtime
        .create_tag("Parser", TagColor::Orange)
        .await
        .unwrap();
    env.runtime
        .create_tag("Équipe", TagColor::Lime)
        .await
        .unwrap();
    let asked_before = server.side_requests().len();
    server.side_reply(side(&serde_json::json!({ "name": " PARSER " })));

    let applied = env.runtime.auto_tag_thread(thread).await.unwrap();

    assert_eq!(applied, parser);
    assert_eq!(names_of(&env.runtime, thread).await, ["Parser"]);
    assert_eq!(env.runtime.thread_tags().await.unwrap().tags.len(), 2);
    let request = server.side_requests()[asked_before].json();
    let asked = request["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    for part in [
        "<existing_tags",
        "- Parser",
        "- Équipe",
        "<thread_title",
        "<transcript",
    ] {
        assert!(asked.contains(part), "{part}: {asked}");
    }
    assert!(asked.contains("USER: Fix the parser"), "{asked}");
    let system = request["system"].to_string();
    assert!(system.contains("`name`"), "{system}");
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_tag_creates_a_tag_with_the_least_used_color_and_requires_a_conversation() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, "Fix the parser").await;
    let empty = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;
    env.runtime
        .create_tag("Urgent", TagColor::Orange)
        .await
        .unwrap();
    let mut events = env.runtime.subscribe();
    server.side_reply(side(&serde_json::json!({ "name": "Parser" })));
    let created = env.runtime.auto_tag_thread(thread).await.unwrap();
    assert_eq!(created.name, "Parser");
    assert_eq!(created.color, TagColor::Pink, "the first color no tag has");
    assert_eq!(names_of(&env.runtime, thread).await, ["Parser"]);
    assert_eq!(events.try_recv().unwrap(), InstanceEvent::TagsChanged);
    assert_eq!(
        events.try_recv().unwrap(),
        InstanceEvent::ThreadChanged { thread }
    );
    assert!(events.try_recv().is_err());

    let asked_before = server.side_requests().len();
    let without_turns = env.runtime.auto_tag_thread(empty).await;
    assert!(matches!(
        without_turns,
        Err(RuntimeError::TagsNotApplied { .. })
    ));
    assert_eq!(server.side_requests().len(), asked_before);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_request_of_auto_tag_counts_in_the_usage_tables_under_its_own_purpose() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, "Fix the parser").await;
    server.side_reply(side(&serde_json::json!({ "name": "Parser" })));

    env.runtime.auto_tag_thread(thread).await.unwrap();

    let db = env.other_connection();
    let tagged: Vec<_> = db
        .request_usage(thread)
        .unwrap()
        .into_iter()
        .filter(|record| record.purpose == Purpose::AutoTag)
        .collect();
    assert_eq!(tagged.len(), 1);
    assert_eq!((tagged[0].usage.input, tagged[0].usage.output), (40, 30));
    let days: Vec<_> = db
        .daily_usage()
        .unwrap()
        .into_iter()
        .filter(|row| row.purpose == Purpose::AutoTag)
        .collect();
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].request_count, 1);
    assert!(
        db.request_usage(thread)
            .unwrap()
            .iter()
            .all(|record| record.purpose != Purpose::CompactionSummary),
        "the tag's request is not a summary"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_tagged_thread_leaves_the_tag() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env.runtime.create_thread_without_project().await.unwrap();
    let parser = env
        .runtime
        .create_tag("Parser", TagColor::Orange)
        .await
        .unwrap();
    env.runtime
        .set_thread_tag(thread.id, parser.id, true)
        .await
        .unwrap();

    env.runtime.delete_thread(thread.id).await.unwrap();

    let left = env.runtime.thread_tags().await.unwrap();
    assert_eq!(left.tags, [parser]);
    assert!(left.applied.is_empty());
}
