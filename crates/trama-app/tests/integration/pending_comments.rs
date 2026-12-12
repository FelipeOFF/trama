//! The comments not sent (#196), as the reference's: the person leaves several on different
//! excerpts and they join a stack above the composer, in the order of the document, under "N
//! comments" and a ⌄ that folds it; ⌥↩ goes from a card to its item and on to the excerpt; the
//! send keys, in a card or in an empty composer, send the composer's text with every comment
//! (L133); ⎋ in a card or an item takes only that comment out and ⌘Z brings it back, while ⎋ in
//! the composer leaves them; the thread keeps them; and interrupting the turn before the agent
//! answers gives the message and its comments back.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, composer_settings};
use trama_core::{CommentEntry, CommentGroup, CommentId, MessageId, ThreadId};

use crate::comments::{chains, click, composing, kept, selected};
use crate::common::{
    Env, PERSON, answer, bounds, document, draft, held, open_thread, open_window, running, shows,
    until,
};

const ANSWER: &str = "The parser reads one token at a time.";

/// Opens a comment with `text` on the excerpt, from the composer.
fn comment(view: &Entity<ThreadView>, excerpt: &str, text: &str, cx: &mut VisualTestContext) {
    view.update_in(cx, ThreadView::focus_composer);
    selected(view, excerpt, cx);
    cx.simulate_input(text);
    until(cx, |cx| composing(view, cx).as_deref() == Some(text));
}

/// The comments not sent, as the stack shows them: each excerpt and text.
fn stacked(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Vec<(String, String)> {
    view.read_with(cx, |view, cx| {
        view.pending_comments(cx)
            .into_iter()
            .map(|(_, quote, text)| (quote, text))
            .collect()
    })
}

fn focused(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> Option<(String, bool)> {
    view.update_in(cx, |view, window, cx| view.focused_comment(window, cx))
}

/// A thread with the answer open in the window.
fn answered_thread<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (ThreadId, Entity<ThreadView>, &'a mut VisualTestContext) {
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(960.)));
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with(ANSWER));
    (thread, view, cx)
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(quote, text)| ((*quote).to_owned(), (*text).to_owned()))
        .collect()
}

#[gpui::test]
fn several_comments_join_a_stack_above_the_composer_in_the_order_of_the_document(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);

    comment(&view, "at a time", "Always?", cx);
    comment(&view, "The parser", "Which one?", cx);
    comment(&view, "one token", "Why one?", cx);

    let expected = owned(&[
        ("The parser", "Which one?"),
        ("one token", "Why one?"),
        ("at a time", "Always?"),
    ]);
    assert_eq!(stacked(&view, cx), expected);
    until(cx, |cx| shows(cx, "pending-comments".to_owned()));
    for key in ["pending-0", "pending-1", "pending-2"] {
        assert!(shows(cx, format!("pending-comment-item-{key}")));
        assert!(shows(cx, format!("pending-comment-quote-{key}")));
        assert!(shows(cx, format!("comment-card-{key}")));
    }
    let first = bounds(cx, "pending-comment-item-pending-1".to_owned());
    let last = bounds(cx, "pending-comment-item-pending-0".to_owned());
    assert!(
        first.top() < last.top(),
        "the stack keeps the document's order"
    );
    // The draft is empty: it starts at the end of the document.
    let draft_start = view.read_with(cx, |view, cx| view.transcript_text(cx).len());
    let composer = crate::common::character(&view, draft_start, cx);
    let stack = bounds(cx, "pending-comments".to_owned());
    assert!(
        stack.bottom() <= composer.top(),
        "the stack sits above the composer"
    );
    until(cx, |_| kept(&env, thread).len() == 3);
    assert!(chains(&env, thread).is_empty());
}

#[gpui::test]
fn the_fold_button_folds_the_stack_under_its_heading(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Why one?", cx);
    until(cx, |cx| {
        shows(cx, "pending-comment-item-pending-0".to_owned())
    });

    click(cx, "pending-comments-fold");

    until(cx, |cx| {
        !shows(cx, "pending-comment-item-pending-0".to_owned())
    });
    assert!(view.read_with(cx, |view, _| view.pending_comments_folded()));
    assert!(shows(cx, "pending-comments-heading".to_owned()));
    assert!(shows(cx, "comment-card-pending-0".to_owned()));
    click(cx, "pending-comments-fold");
    until(cx, |cx| {
        shows(cx, "pending-comment-item-pending-0".to_owned())
    });
}

#[gpui::test]
fn alt_enter_goes_from_the_card_to_the_item_and_to_the_excerpt(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Why one?", cx);
    assert_eq!(focused(&view, cx), Some(("pending-0".to_owned(), false)));

    cx.simulate_keystrokes("alt-enter");
    until(cx, |cx| {
        focused(&view, cx) == Some(("pending-0".to_owned(), true))
    });
    cx.simulate_keystrokes("alt-enter");
    until(cx, |cx| {
        focused(&view, cx).is_none() && view.read_with(cx, ThreadView::selected_text) == "one token"
    });
    cx.simulate_keystrokes("alt-enter");
    until(cx, |cx| {
        focused(&view, cx) == Some(("pending-0".to_owned(), false))
    });

    // A click on the item leads to the excerpt too.
    view.update_in(cx, ThreadView::focus_composer);
    view.update_in(cx, |view, window, cx| view.set_draft("x", window, cx));
    click(cx, "pending-comment-item-pending-0");
    until(cx, |cx| {
        view.read_with(cx, ThreadView::selected_text) == "one token"
    });
}

#[gpui::test]
fn the_send_keys_in_a_card_send_the_composers_text_with_every_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    env.server.reply(answer("Both answered."));
    comment(&view, "one token", "Why one?", cx);
    comment(&view, "The parser", "Which one?", cx);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("And the tests?", window, cx);
        view.focus_comment("pending-0", window, cx);
    });

    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Both answered.")
    });
    assert!(stacked(&view, cx).is_empty());
    assert!(!shows(cx, "pending-comments".to_owned()));
    let delivered = chains(&env, thread);
    let quotes: Vec<&str> = delivered
        .iter()
        .map(|chain| chain.group.quote.as_str())
        .collect();
    assert_eq!(quotes, ["The parser", "one token"]);
    assert!(crate::common::asked(&env, "And the tests?"));
    until(cx, |cx| {
        document(&view, cx).contains("And the tests?\n\n2 comments")
    });
    until(cx, |_| kept(&env, thread).is_empty());
}

#[gpui::test]
fn the_send_keys_in_an_empty_composer_send_a_turn_of_comments_alone(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    env.server.reply(answer("Noted."));
    comment(&view, "one token", "Why one?", cx);
    comment(&view, "The parser", "  ", cx);
    view.update_in(cx, ThreadView::focus_composer);
    assert!(view.read_with(cx, ThreadView::can_send));

    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Noted.")
    });
    let delivered = chains(&env, thread);
    assert_eq!(delivered.len(), 1, "the blank comment is dropped");
    assert_eq!(
        delivered[0].group.comments,
        [CommentEntry::new(PERSON, "Why one?")]
    );
    assert!(stacked(&view, cx).is_empty());
    until(cx, |cx| document(&view, cx).contains("1 comment"));
}

#[gpui::test]
fn escape_takes_out_only_that_comment_and_cmd_z_brings_it_back(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Why one?", cx);
    comment(&view, "The parser", "Which one?", cx);

    cx.simulate_keystrokes("escape");

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("one token", "Why one?")])
    });
    until(cx, |_| kept(&env, thread).len() == 1);
    // ⎋ in the composer leaves the comments.
    cx.simulate_keystrokes("escape");
    assert_eq!(stacked(&view, cx).len(), 1);

    cx.simulate_keystrokes("cmd-z");

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("The parser", "Which one?"), ("one token", "Why one?")])
    });
    until(cx, |_| kept(&env, thread).len() == 2);
    assert_eq!(draft(&view, cx), "");
}

#[gpui::test]
fn cmd_z_undoes_typing_then_restores_the_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Why one?", cx);
    cx.simulate_keystrokes("escape");
    until(cx, |cx| stacked(&view, cx).is_empty());
    // The caret leaves the excerpt for the composer, where the person types.
    view.update_in(cx, |view, window, cx| view.set_draft("", window, cx));
    cx.simulate_input("Hi");

    cx.simulate_keystrokes("cmd-z");

    until(cx, |cx| draft(&view, cx).is_empty());
    assert!(stacked(&view, cx).is_empty());
    cx.simulate_keystrokes("cmd-z");
    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("one token", "Why one?")])
    });
}

#[gpui::test]
fn escape_in_the_stack_takes_out_its_comment(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Why one?", cx);
    comment(&view, "The parser", "Which one?", cx);
    view.update_in(cx, |view, window, cx| {
        view.show_pending_item("pending-0", window, cx);
    });
    until(cx, |cx| {
        focused(&view, cx) == Some(("pending-0".to_owned(), true))
    });

    cx.simulate_keystrokes("escape");

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("The parser", "Which one?")])
    });
    until(cx, |_| kept(&env, thread).len() == 1);
}

#[gpui::test]
fn the_send_keys_in_the_stack_send_the_turn(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    env.server.reply(answer("Noted."));
    comment(&view, "one token", "Why one?", cx);
    view.update_in(cx, |view, window, cx| {
        view.show_pending_item("pending-0", window, cx);
    });
    until(cx, |cx| {
        focused(&view, cx) == Some(("pending-0".to_owned(), true))
    });

    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Noted.")
    });
    assert_eq!(chains(&env, thread).len(), 1);
}

#[gpui::test]
fn interrupting_before_the_answer_gives_the_message_and_its_comments_back(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    let (reply, release) = held("Too late.");
    env.server.reply(reply);
    comment(&view, "one token", "Why one?", cx);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("And the tests?", window, cx);
        view.send(window, cx);
    });
    until(cx, |cx| running(&view, cx) && stacked(&view, cx).is_empty());

    view.update_in(cx, |view, window, cx| {
        view.set_draft("Already composing", window, cx);
        view.cancel(cx);
    });

    until(cx, |cx| {
        !running(&view, cx)
            && draft(&view, cx) == "And the tests?\n\nAlready composing"
            && stacked(&view, cx) == owned(&[("one token", "Why one?")])
    });
    release.notify_waiters();
    until(cx, |cx| !document(&view, cx).contains("And the tests?"));
    assert!(chains(&env, thread).is_empty());
    until(cx, |_| {
        kept(&env, thread)
            .first()
            .is_some_and(|group| group.comments == [CommentEntry::new(PERSON, "Why one?")])
    });
}

#[gpui::test]
fn stop_restores_an_unanswered_turn_opened_from_the_queue(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    let (first, first_release) = held("First finished.");
    let (next, next_release) = held("Too late.");
    env.server.reply(first);
    env.server.reply(next);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Keep running", window, cx);
        view.send(window, cx);
    });
    until(cx, |_| crate::common::asked(&env, "Keep running"));
    comment(&view, "one token", "Why one?", cx);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Queued prompt", window, cx);
        view.send(window, cx);
    });
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.store().read(cx).queue() == ["Queued prompt\n1 comment"]
        })
    });
    first_release.notify_one();
    until(cx, |_| crate::common::asked(&env, "Queued prompt"));
    until(cx, |cx| {
        running(&view, cx)
            && document(&view, cx).contains("First finished.")
            && view.read_with(cx, |view, cx| view.store().read(cx).queue().is_empty())
    });

    view.update_in(cx, |view, _, cx| view.cancel(cx));

    until(cx, |cx| {
        !running(&view, cx)
            && draft(&view, cx) == "Queued prompt"
            && stacked(&view, cx) == owned(&[("one token", "Why one?")])
    });
    next_release.notify_one();
    assert!(chains(&env, thread).is_empty());
}

#[gpui::test]
fn turning_one_pending_comment_into_a_note_keeps_the_other(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Why one?", cx);
    comment(&view, "The parser", "Which one?", cx);
    until(cx, |_| kept(&env, thread).len() == 2);

    view.update_in(cx, ThreadView::turn_comment_into_note);

    until(cx, |_| {
        let groups = kept(&env, thread);
        groups.len() == 1 && groups[0].quote == "one token"
    });
    assert_eq!(stacked(&view, cx), owned(&[("one token", "Why one?")]));
}

#[gpui::test]
fn the_comments_not_sent_come_back_when_the_app_opens_the_thread_again(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, vcx) = env.open(cx);
    let view = open_thread(&window, thread, vcx);
    until(vcx, |cx| document(&view, cx).ends_with(ANSWER));
    comment(&view, "one token", "Why one?", vcx);
    comment(&view, "The parser", "Which one?", vcx);
    until(vcx, |_| kept(&env, thread).len() == 2);

    // The app opens again on the same instance, with another runtime.
    let account = Arc::new(trama_app::LocalAccount::named(PERSON));
    let (window, cx) = open_window(&mut vcx.cx, env.restarted_host(), account);
    let view = open_thread(&window, thread, cx);

    until(cx, |cx| stacked(&view, cx).len() == 2);
    assert_eq!(
        stacked(&view, cx),
        owned(&[("The parser", "Which one?"), ("one token", "Why one?")])
    );
    until(cx, |cx| shows(cx, "pending-comments".to_owned()));
}

#[gpui::test]
fn an_excerpt_missing_after_reopen_stays_in_the_stack(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let groups = vec![CommentGroup {
        id: Some(CommentId::new()),
        message: MessageId::new(),
        offset: 0,
        before: String::new(),
        quote: "Old excerpt".to_owned(),
        after: String::new(),
        comments: vec![CommentEntry::new(PERSON, "Review this")],
        file: None,
    }];
    env.tokio
        .block_on(env.runtime().set_pending_comments(thread, groups.clone()))
        .unwrap();

    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("Old excerpt", "Review this")])
    });
    click(cx, "pending-comment-item-pending-0");
    assert_eq!(focused(&view, cx), Some(("pending-0".to_owned(), true)));
    assert_eq!(draft(&view, cx), "");
    assert_eq!(kept(&env, thread), groups);
}

#[gpui::test]
fn sending_an_edited_snapshot_from_another_view_refreshes_the_stack(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    comment(&view, "one token", "Old comment", cx);
    until(cx, |_| {
        let groups = kept(&env, thread);
        groups.len() == 1 && groups[0].comments[0].text == "Old comment"
    });
    let mut groups = kept(&env, thread);
    groups[0].comments[0].text = "New comment".to_owned();
    env.tokio
        .block_on(env.runtime().set_pending_comments(thread, groups.clone()))
        .unwrap();

    view.update_in(cx, |view, window, cx| {
        view.set_draft("Keep my draft", window, cx);
        view.send(window, cx);
    });

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("one token", "New comment")])
    });
    assert_eq!(draft(&view, cx), "Keep my draft");
    assert!(chains(&env, thread).is_empty());
    assert_eq!(kept(&env, thread), groups);
}

#[gpui::test]
fn every_delivered_comment_keeps_its_card_under_its_excerpt(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, view, cx) = answered_thread(&env, cx);
    env.server.reply(answer("Noted."));
    comment(&view, "one token", "Why one?", cx);
    comment(&view, "The parser", "Which one?", cx);
    view.update_in(cx, ThreadView::focus_composer);

    cx.simulate_keystrokes(composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Noted.")
    });
    let delivered = chains(&env, thread);
    assert_eq!(delivered.len(), 2);
    for chain in delivered {
        let card = format!("comment-card-{}", chain.group.id.unwrap());
        until(cx, |cx| shows(cx, card.clone()));
    }
}

#[gpui::test]
fn the_card_shows_under_a_line_that_starts_with_hidden_markers(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(
        "**Verdict:** engineering well above average.\n\nNext.",
    ));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with("Next."));
    comment(&view, "well above average", "Above?", cx);

    // The caret leaves the line, whose `**` markers fold.
    view.update_in(cx, |view, window, cx| view.set_draft("", window, cx));

    until(cx, |cx| shows(cx, "comment-card-pending-0".to_owned()));
    let card = bounds(cx, "comment-card-pending-0".to_owned());
    let next = view.read_with(cx, |view, _| view.document().text.find("Next.").unwrap());
    let next = crate::common::character(&view, next, cx);
    assert!(
        card.bottom() <= next.top(),
        "the card sits before the next paragraph"
    );
}
