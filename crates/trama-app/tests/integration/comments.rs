//! Comments on the transcript (#177), in the GPUI test context: typing on a selected excerpt, or
//! ⌥⌘M, opens a comment under it; ⎋ cancels it, the send keys send it as a message that shows
//! "1 comment" and the fork keys send it to a new fork; the agent's `<comment-reply>` joins the
//! comment's card as it streams, a thread opened again shows its comments, and the comment not
//! sent yet comes back with the thread (L87).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use std::sync::Arc;
use trama_app::{ThreadView, composer_settings, transcript::Block};

use trama_core::{CommentEntry, CommentGroup, CommentThread, Highlight, ThreadId};

use crate::common::{
    Env, PERSON, Piece, Reply, answer, anthropic, bounds, document, open_thread, open_window,
    running, shows, until,
};

const ANSWER: &str = "The parser reads one token at a time.";
const REPLY: &str =
    "Right.\n<comment-reply>\n<quote>one token</quote>\nOne token per call.\n</comment-reply>";

pub fn selected(view: &Entity<ThreadView>, text: &str, cx: &mut VisualTestContext) {
    view.update_in(cx, |view, window, cx| {
        let start = view.document().text.find(text).unwrap();
        view.select_transcript(start..start + text.len(), window, cx);
    });
}

/// The thread's comment chains, as the runtime reads them.
pub fn chains(env: &Env, thread: ThreadId) -> Vec<CommentThread> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.comment_threads(thread).await }),
        )
        .unwrap()
        .unwrap()
}

/// The comments the thread keeps unsent, as the runtime reads them.
pub fn kept(env: &Env, thread: ThreadId) -> Vec<CommentGroup> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.pending_comments(thread).await }),
        )
        .unwrap()
        .unwrap()
}

fn highlights(env: &Env, thread: ThreadId) -> Vec<Highlight> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.highlights(thread).await }),
        )
        .unwrap()
        .unwrap()
}

pub fn composing(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Option<String> {
    view.read_with(cx, ThreadView::comment_text)
}

pub fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// The key of the "N comments" line of the transcript.
pub fn comments_key(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Option<String> {
    view.read_with(cx, |view, _| {
        view.document()
            .blocks
            .iter()
            .find_map(|placed| match &placed.block {
                Block::Comments { key, .. } => Some(key.clone()),
                _ => None,
            })
    })
}

#[gpui::test]
fn typing_on_a_selected_excerpt_opens_a_comment_under_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));

    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");

    until(cx, |cx| composing(&view, cx).as_deref() == Some("Why one?"));
    assert_eq!(
        view.read_with(cx, |view, _| view.comment_quote().map(str::to_owned)),
        Some("one token".to_owned())
    );
    until(cx, |cx| shows(cx, "comment-card-pending-0".to_owned()));
    assert!(shows(cx, "comment-editor-pending-0".to_owned()));
    assert!(shows(cx, "comment-edit-pending-0".to_owned()));
    assert!(shows(cx, "comment-note-pending-0".to_owned()));
    let excerpt = view.read_with(cx, |view, _| {
        view.document().text.find("one token").unwrap()
    });
    let card = bounds(cx, "comment-card-pending-0".to_owned());
    let line = crate::common::character(&view, excerpt, cx);
    assert!(
        card.top() >= line.bottom(),
        "the card sits under the excerpt"
    );
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
}

#[gpui::test]
fn comment_on_selection_opens_an_empty_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));

    selected(&view, "The parser", cx);
    cx.simulate_keystrokes("alt-cmd-m");

    until(cx, |cx| composing(&view, cx).as_deref() == Some(""));
    cx.simulate_input("And the lexer?");
    until(cx, |cx| {
        composing(&view, cx).as_deref() == Some("And the lexer?")
    });
}

#[gpui::test]
fn a_second_selection_opens_a_second_comment_and_keeps_the_first(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));

    selected(&view, "one token", cx);
    cx.simulate_input("What about errors?");
    until(cx, |cx| {
        composing(&view, cx).as_deref() == Some("What about errors?")
    });

    view.update_in(cx, ThreadView::focus_composer);
    selected(&view, "the parser", cx);
    cx.simulate_keystrokes("alt-cmd-m");
    cx.simulate_input("And this?");

    until(cx, |cx| {
        composing(&view, cx).as_deref() == Some("And this?")
    });
    let pending = view.read_with(cx, ThreadView::pending_comments);
    let said: Vec<(&str, &str)> = pending
        .iter()
        .map(|(_, quote, text)| (quote.as_str(), text.as_str()))
        .collect();
    // The order of the document: the person's question comes before the answer.
    assert_eq!(
        said,
        [
            ("the parser", "And this?"),
            ("one token", "What about errors?")
        ]
    );
    assert!(shows(cx, "comment-card-pending-0".to_owned()));
    assert!(shows(cx, "comment-card-pending-1".to_owned()));
}

#[gpui::test]
fn escape_cancels_the_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Never mind");
    until(cx, |cx| shows(cx, "comment-card-pending-0".to_owned()));

    cx.simulate_keystrokes("escape");

    until(cx, |cx| composing(&view, cx).is_none());
    until(cx, |cx| !shows(cx, "comment-card-pending-0".to_owned()));
    assert!(chains(&env, thread).is_empty());
}

#[gpui::test]
fn an_archived_thread_refuses_the_comment_and_restores_its_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    until(cx, |cx| shows(cx, "comment-editor-pending-0".to_owned()));
    let store = view.read_with(cx, |view, _| view.store().clone());
    view.update_in(cx, |view, window, cx| {
        env.tokio
            .block_on(env.runtime().archive_thread(thread))
            .unwrap();
        view.send_comment(window, cx);
    });

    until(cx, |cx| {
        store.read_with(cx, |store, _| store.error().is_some())
    });
    until(cx, |_| {
        let kept = kept(&env, thread);
        kept.len() == 1 && kept[0].comments == [CommentEntry::new(PERSON, "Why one?")]
    });
    assert!(chains(&env, thread).is_empty());
}

#[gpui::test]
fn the_send_keys_send_the_comment_which_the_message_shows_as_one_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    env.server.reply(answer(REPLY));
    let (window, cx) = env.open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(960.)));
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    until(cx, |cx| {
        shows(cx, "comment-editor-pending-0".to_owned())
            && kept(&env, thread)
                .first()
                .is_some_and(|group| group.comments == [CommentEntry::new(PERSON, "Why one?")])
    });

    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| composing(&view, cx).is_none());
    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Right.")
    });
    let delivered = chains(&env, thread);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].group.quote, "one token");
    assert_eq!(
        delivered[0].group.comments,
        [CommentEntry::new(PERSON, "Why one?")]
    );
    assert!(
        delivered[0].group.before.ends_with("reads "),
        "{:?}",
        delivered[0].group.before
    );
    assert!(
        crate::common::asked(&env, "<quote>one token</quote>"),
        "the model got the comment"
    );
    assert!(!document(&view, cx).contains("comment-reply"));
    let id = delivered[0].group.id.unwrap();
    let card = format!("comment-entry-{id}-1");
    // The live prompt uses its turn index until the store loads its recorded message ID.
    let key = format!("comments-{}", delivered[0].delivered_in);
    let row = format!("comments-{key}");
    until(cx, |cx| {
        comments_key(&view, cx).as_deref() == Some(key.as_str())
            && shows(cx, row.clone())
            && shows(cx, card.clone())
    });
    assert!(document(&view, cx).contains("1 comment"));

    click(cx, &row);
    until(cx, |cx| shows(cx, format!("comments-open-{key}")));
    assert!(shows(cx, "comments-quote-0".to_owned()));
    assert!(shows(cx, "comments-entry-0-0".to_owned()));

    let indicator = format!("delivered-comment-indicator-{id}");
    click(cx, &indicator);
    until(cx, |cx| {
        !shows(cx, card.clone()) && shows(cx, indicator.clone())
    });
    click(cx, &indicator);
    until(cx, |cx| shows(cx, card.clone()));

    selected(&view, "one token", cx);
    cx.simulate_keystrokes("alt-enter");
    assert_eq!(view.read_with(cx, ThreadView::selected_text), "1 comment");
    cx.simulate_keystrokes("alt-enter");
    assert_eq!(view.read_with(cx, ThreadView::selected_text), "one token");
}

#[gpui::test]
fn the_agents_reply_shows_in_the_comments_card(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    env.server
        .reply(answer(REPLY.strip_prefix("Right.\n").unwrap()));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    cx.simulate_keystrokes(composer_settings::send_keys());
    until(cx, |cx| {
        !running(&view, cx) && comments_key(&view, cx).is_some()
    });

    let delivered = chains(&env, thread);
    let card = delivered[0].group.id.unwrap();
    // The reply joins the card once the store reads the recorded turn.
    until(cx, |cx| shows(cx, format!("comment-entry-{card}-1")));
    assert!(shows(cx, format!("comment-card-{card}")));
    assert!(shows(cx, format!("comment-entry-{card}-0")));
    let shown = view.read_with(cx, ThreadView::comment_threads);
    assert_eq!(shown[0].chain()[1].text, "One token per call.");
}

#[gpui::test]
fn the_draft_sent_while_a_comment_is_written_takes_the_comment_along(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    env.server.reply(answer("Both answered."));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    until(cx, |cx| shows(cx, "comment-editor-pending-0".to_owned()));
    view.update_in(cx, |view, window, cx| {
        view.set_draft("And the tests?", window, cx);
        view.send(window, cx);
    });

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Both answered.")
    });
    assert!(composing(&view, cx).is_none());
    let delivered = chains(&env, thread);
    assert_eq!(delivered.len(), 1);
    until(cx, |cx| {
        document(&view, cx).contains("And the tests?\n\n1 comment")
    });
}

#[gpui::test]
fn send_comment_to_fork_opens_a_fork_with_the_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let origin = env.answered("How does the parser work?");
    env.server.reply(answer(REPLY));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    until(cx, |cx| shows(cx, "comment-editor-pending-0".to_owned()));

    cx.simulate_keystrokes(composer_settings::fork_keys());

    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() != origin && store.loaded() && !store.is_running()
            })
        })
    });
    let fork = window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .unwrap()
            .read(cx)
            .store()
            .read(cx)
            .thread()
    });
    until(cx, |_| {
        chains(&env, fork)
            .first()
            .is_some_and(|chain| !chain.replies.is_empty())
    });
    assert_eq!(chains(&env, fork)[0].group.quote, "one token");
    let group = &chains(&env, fork)[0].group;
    let card = format!("comment-card-{}", group.id.unwrap());
    until(cx, |cx| shows(cx, card.clone()));
    assert!(chains(&env, origin).is_empty());
}

#[gpui::test]
fn turn_into_note_keeps_the_comment_as_a_highlight_note(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Check the lexer");
    until(cx, |cx| shows(cx, "comment-note-pending-0".to_owned()));

    click(cx, "comment-note-pending-0");

    until(cx, |_| highlights(&env, thread).len() == 1);
    let note = highlights(&env, thread).remove(0);
    assert_eq!(note.excerpt, "one token");
    assert_eq!(note.note.as_deref(), Some("Check the lexer"));
    assert!(composing(&view, cx).is_none());
    assert!(chains(&env, thread).is_empty());
}

#[gpui::test]
fn the_comments_come_back_when_the_app_opens_the_thread_again(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    env.server.reply(answer(REPLY));
    let (window, vcx) = env.open(cx);
    let view = open_thread(&window, thread, vcx);
    until(vcx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", vcx);
    vcx.simulate_input("Why one?");
    vcx.simulate_keystrokes(composer_settings::send_keys());
    until(vcx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Right.")
    });
    let delivered = chains(&env, thread).remove(0);

    // The app opens again on the same instance, with another runtime.
    let account = Arc::new(trama_app::LocalAccount::named(PERSON));
    let (window, cx) = open_window(&mut vcx.cx, env.restarted_host(), account);
    let view = open_thread(&window, thread, cx);

    let card = delivered.group.id.unwrap();
    until(cx, |cx| shows(cx, format!("comment-card-{card}")));
    assert!(shows(cx, format!("comment-entry-{card}-0")));
    assert!(shows(cx, format!("comment-entry-{card}-1")));
    assert!(comments_key(&view, cx).is_some());
    assert!(document(&view, cx).contains("1 comment"));
}

#[gpui::test]
fn the_edit_icon_of_a_delivered_comment_continues_its_chain(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    env.server.reply(answer(REPLY));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    cx.simulate_keystrokes(composer_settings::send_keys());
    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Right.")
    });
    let delivered = chains(&env, thread).remove(0);
    let card = delivered.group.id.unwrap();
    // The agent's reply is in the recorded chain the edit icon continues.
    until(cx, |cx| shows(cx, format!("comment-entry-{card}-1")));
    env.server.reply(answer("Got it."));

    click(cx, &format!("comment-edit-{card}"));
    until(cx, |cx| composing(&view, cx).as_deref() == Some(""));
    cx.simulate_input("Thanks, and the lexer?");
    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Got it.")
    });
    let continued = chains(&env, thread);
    assert_eq!(continued.len(), 1, "the chain goes on");
    let said: Vec<(&str, &str)> = continued[0]
        .group
        .comments
        .iter()
        .map(|entry| (entry.from.as_str(), entry.text.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            (PERSON, "Why one?"),
            (trama_core::AGENT_AUTHOR, "One token per call."),
            (PERSON, "Thanks, and the lexer?"),
        ]
    );
    assert!(crate::common::asked(
        &env,
        "from=\\\"agent\\\">One token per call."
    ));
}

#[gpui::test]
fn the_edit_icon_of_the_comment_being_written_goes_back_to_its_text(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why");
    until(cx, |cx| shows(cx, "comment-edit-pending-0".to_owned()));
    view.update_in(cx, ThreadView::focus_composer);

    click(cx, "comment-edit-pending-0");
    cx.simulate_input(" one?");

    until(cx, |cx| composing(&view, cx).as_deref() == Some("Why one?"));
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
}

#[gpui::test]
fn the_comment_not_sent_comes_back_when_the_app_opens_the_thread_again(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, vcx) = env.open(cx);
    let view = open_thread(&window, thread, vcx);
    until(vcx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", vcx);
    vcx.simulate_input("Why one?");
    until(vcx, |_| {
        kept(&env, thread).first().is_some_and(|group| {
            group.quote == "one token" && group.comments == [CommentEntry::new(PERSON, "Why one?")]
        })
    });

    // The app opens again on the same instance, with another runtime.
    let account = Arc::new(trama_app::LocalAccount::named(PERSON));
    let (window, cx) = open_window(&mut vcx.cx, env.restarted_host(), account);
    let view = open_thread(&window, thread, cx);

    until(cx, |cx| composing(&view, cx).as_deref() == Some("Why one?"));
    assert_eq!(
        view.read_with(cx, |view, _| view.comment_quote().map(str::to_owned)),
        Some("one token".to_owned())
    );
    assert!(shows(cx, "comment-card-pending-0".to_owned()));
    // The comment comes back without the focus; its edit icon goes back to its text.
    click(cx, "comment-edit-pending-0");
    cx.simulate_keystrokes("escape");
    until(cx, |_| kept(&env, thread).is_empty());
}

#[gpui::test]
fn the_saved_comment_uses_the_redaction_rules_of_its_workspace(cx: &mut TestAppContext) {
    let env = Env::new();
    let settings = env.project().join(".trama");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("settings.json"),
        r#"{"redaction":{"patterns":[{"type":"local","regex":"LOCAL_[0-9]+"}]}}"#,
    )
    .unwrap();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));

    selected(&view, "one token", cx);
    cx.simulate_input("Why LOCAL_12345?");

    until(cx, |_| {
        kept(&env, thread).first().is_some_and(|group| {
            group.comments == [CommentEntry::new(PERSON, "Why [redacted:local]?")]
        })
    });
}

#[gpui::test]
fn switching_back_to_a_running_thread_restores_its_unsent_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    env.server.reply(answer("Unrelated."));
    let other = env.answered("Another thread");
    let release = Arc::new(tokio::sync::Notify::new());
    env.server.reply(
        Reply::sse(
            anthropic::message_start("msg_2", 12) + &anthropic::text_block(0, &["Still working."]),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(
            anthropic::message_end("end_turn", 3).into_bytes(),
        )),
    );
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    cx.simulate_input("Continue");
    cx.simulate_keystrokes(composer_settings::send_keys());
    until(cx, |cx| {
        running(&view, cx) && document(&view, cx).contains("Still working.")
    });
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    assert_eq!(composing(&view, cx).as_deref(), Some("Why one?"));

    open_thread(&window, other, cx);
    let reopened = open_thread(&window, thread, cx);
    until(cx, |cx| {
        composing(&reopened, cx).as_deref() == Some("Why one?")
    });

    release.notify_one();
    until(cx, |cx| !running(&reopened, cx));
}

#[gpui::test]
fn the_agents_reply_streams_into_the_comments_card(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let release = Arc::new(tokio::sync::Notify::new());
    env.server.reply(
        Reply::sse(
            anthropic::message_start("msg_2", 12)
                + &anthropic::text_block(
                    0,
                    &["<comment-reply>\n<quote>one token</quote>\nOne token"],
                ),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(
            anthropic::message_end("end_turn", 3).into_bytes(),
        )),
    );
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    selected(&view, "one token", cx);
    cx.simulate_input("Why one?");
    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| {
        running(&view, cx)
            && view
                .read_with(cx, ThreadView::comment_threads)
                .first()
                .is_some_and(|thread| {
                    thread.chain().get(1).map(|reply| reply.text.as_str()) == Some("One token")
                })
    });
    let card = chains(&env, thread)[0].group.id.unwrap();
    until(cx, |cx| shows(cx, format!("comment-entry-{card}-1")));
    // A sent comment is kept no more.
    until(cx, |_| kept(&env, thread).is_empty());
    release.notify_one();
    until(cx, |cx| !running(&view, cx));
}

const IMPORTED_ANSWER: &str = "🙂aaa";
const IMPORTED_QUOTE: &str = "aa";
const IMPORTED_OFFSET: usize = "🙂a".len();

/// A thread brought from another app (#193) whose excerpt overlaps another occurrence.
fn imported_with_comment(env: &Env, checkout: trama_core::CheckoutId) -> ThreadId {
    use trama_core::{ContentBlock, MessageId, ModelRef, Role, StopReason, Timestamp, TurnState};
    use trama_db::{ImportedAddition, ImportedSegment, ImportedThread, ImportedTurn};
    let segment = |key: &str, role, text: &str, at| ImportedSegment {
        key: key.to_owned(),
        role,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
        created_at: Timestamp::from_millis(at),
    };
    let turn = |segments, at| ImportedTurn {
        model: ModelRef::new("delta", "unknown"),
        state: TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        started_at: Timestamp::from_millis(at),
        finished_at: Timestamp::from_millis(at + 1),
        segments,
    };
    let thread = ImportedThread {
        source: "delta".to_owned(),
        source_id: "th-comentada".to_owned(),
        checkout,
        primary: None,
        title: Some("Importada".to_owned()),
        archived: false,
        created_at: Timestamp::from_millis(1_000),
        metadata: None,
        tag: None,
        read_only: None,
        turns: vec![
            turn(
                vec![
                    segment("u1", Role::User, "How does the parser work?", 1_000),
                    segment("a1", Role::Assistant, IMPORTED_ANSWER, 1_001),
                ],
                1_000,
            ),
            turn(vec![segment("u2", Role::User, "Thanks", 2_000)], 2_000),
        ],
        additions: vec![ImportedAddition::Comments {
            key: "comment:c1".to_owned(),
            segment: "u2".to_owned(),
            target: "a1".to_owned(),
            target_role: Role::Assistant,
            group: CommentGroup {
                id: None,
                message: MessageId::new(),
                offset: IMPORTED_OFFSET,
                before: String::new(),
                quote: IMPORTED_QUOTE.to_owned(),
                after: String::new(),
                comments: vec![CommentEntry::new(PERSON, "Why one?")],
                file: None,
            },
            comments: 1,
        }],
    };
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.import_thread(thread).await }),
        )
        .unwrap()
        .unwrap()
        .thread()
}

#[gpui::test]
fn an_imported_comment_selects_the_second_overlapping_quote(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let local = env.answered("How does the parser work?");
    let checkout = chains_checkout(&env, local);
    let thread = imported_with_comment(&env, checkout);
    let answer_message = chains(&env, thread).remove(0).group.message;
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        shows(
            cx,
            format!("comment-card-{answer_message}-{IMPORTED_OFFSET}"),
        )
    });
    assert!(document(&view, cx).contains("1 comment"));
    let second = document(&view, cx).find(IMPORTED_ANSWER).unwrap() + IMPORTED_OFFSET;
    selected(&view, "1 comment", cx);
    cx.simulate_keystrokes("alt-enter");
    let range = view.read_with(cx, ThreadView::selected_range);
    assert_eq!(range, second..second + IMPORTED_QUOTE.len());
}

/// The checkout the thread works in.
fn chains_checkout(env: &Env, thread: ThreadId) -> trama_core::CheckoutId {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.transcript(thread).await }),
        )
        .unwrap()
        .unwrap()
        .thread
        .checkout_id
}
