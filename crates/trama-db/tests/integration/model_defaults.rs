//! The default model of a thread in the database (L187, L189, L190): the threads born without a
//! model asked are on it, a model asked takes the thread off it only in the write that opens the
//! turn, and the thinking effort chosen on the default is kept apart from the choice of model.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{env, model, text};
use trama_core::{Effort, LeaseOwnerId, StopReason, ThreadId, TurnId, TurnState};
use trama_db::{ModelChoice, ModelDefault, SendNowRequest};

fn following(env: &mut common::Env) -> ThreadId {
    let thread = env.thread();
    env.db.set_model_follows_default(thread.id, true).unwrap();
    thread.id
}

#[test]
fn a_thread_is_born_on_the_default_only_when_no_model_is_asked() {
    let mut env = env();
    let managed = env.dir.path().join("threads");

    let asked = env.thread().id;
    let born = env
        .db
        .create_thread_in(
            ThreadId::new(),
            env.opened.checkout.id,
            None,
            None,
            (None, true),
        )
        .unwrap()
        .id;
    let empty = env
        .db
        .create_project_thread(env.opened.workspace.id, None)
        .unwrap()
        .id;
    let without_project = env.db.create_thread_without_project(&managed).unwrap().id;

    assert_eq!(env.db.model_default(asked).unwrap(), None);
    for thread in [born, empty, without_project] {
        assert_eq!(
            env.db.model_default(thread).unwrap(),
            Some(ModelDefault::default())
        );
    }
}

#[test]
fn the_effort_on_the_default_is_kept_apart_and_puts_the_thread_on_the_default() {
    let mut env = env();
    let thread = env.thread().id;

    env.db
        .set_default_model_effort(thread, Some(Effort::Max))
        .unwrap();
    let chosen = env.db.model_default(thread).unwrap();
    env.db.set_model_follows_default(thread, true).unwrap();
    let again = env.db.model_default(thread).unwrap();
    env.db.set_default_model_effort(thread, None).unwrap();
    let cleared = env.db.model_default(thread).unwrap();
    env.db.set_model_follows_default(thread, false).unwrap();

    assert_eq!(
        chosen,
        Some(ModelDefault {
            effort: Some(Effort::Max)
        })
    );
    assert_eq!(again, chosen);
    assert_eq!(cleared, Some(ModelDefault { effort: None }));
    assert_eq!(env.db.model_default(thread).unwrap(), None);
    assert!(!env.db.model_follows_default(thread).unwrap());
}

#[test]
fn a_model_asked_leaves_the_default_only_when_its_prompt_opens_the_turn() {
    let mut env = env();
    let thread = following(&mut env);
    let version = env.db.thread(thread).unwrap().mutation_version;

    let kept = env
        .db
        .submit_prompt_with_drafts(thread, text("padrão"), model(), version, None, None)
        .unwrap();
    let on_default = env.db.model_follows_default(thread).unwrap();
    let version = env.db.thread(thread).unwrap().mutation_version;
    let queued = env
        .db
        .submit_prompt_with_drafts(
            thread,
            text("na fila"),
            ModelChoice::asked(model()),
            version,
            None,
            None,
        )
        .unwrap();
    let after_queue = env.db.model_follows_default(thread).unwrap();
    let other = following(&mut env);
    let version = env.db.thread(other).unwrap().mutation_version;
    let opened = env
        .db
        .submit_prompt_with_drafts(
            other,
            text("no Opus"),
            ModelChoice::asked(model()),
            version,
            None,
            None,
        )
        .unwrap();

    assert!(kept.turn().is_some());
    assert!(on_default);
    assert!(queued.queued().is_some());
    assert!(after_queue);
    assert!(opened.turn().is_some());
    assert!(!env.db.model_follows_default(other).unwrap());
}

#[test]
fn a_send_now_that_asks_for_a_model_leaves_the_default_when_it_is_recorded() {
    let mut env = env();
    let thread = following(&mut env);
    let request = SendNowRequest {
        turn: TurnId::new(),
        owner: LeaseOwnerId::new(),
        model: model(),
        content: text("agora"),
        environments: None,
        skill: None,
    };
    let version = env.db.thread(thread).unwrap().mutation_version;

    let refused =
        env.db
            .request_send_now_with_drafts(ThreadId::new(), &request, version, None, (None, true));
    let still = env.db.model_follows_default(thread).unwrap();
    let sent = env
        .db
        .request_send_now_with_drafts(thread, &request, version, None, (None, true))
        .unwrap();

    assert!(refused.is_err());
    assert!(still);
    assert!(sent.is_some());
    assert!(!env.db.model_follows_default(thread).unwrap());
}

#[test]
fn an_edit_that_asks_for_a_model_leaves_the_default_unless_it_is_refused() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db.set_model_follows_default(thread.id, true).unwrap();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&thread);

    let refused = env.db.edit_message(
        thread.id,
        prompt,
        text("outro"),
        ModelChoice::asked(model()),
        version,
    );
    let still = env.db.model_follows_default(thread.id).unwrap();
    env.db
        .close_turn(
            turn.id,
            None,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            env.version(&thread),
        )
        .unwrap();
    let edited = env.db.edit_message(
        thread.id,
        prompt,
        text("editado"),
        ModelChoice::asked(model()),
        env.version(&thread),
    );

    assert!(refused.is_err());
    assert!(still);
    assert!(edited.is_ok());
    assert!(!env.db.model_follows_default(thread.id).unwrap());
}
