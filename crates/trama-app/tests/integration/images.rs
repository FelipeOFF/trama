//! Images and pasted text in the composer (L40, image 8), in the GPUI test context with the
//! runtime inside the app over the fake provider: a pasted or dropped image shows in the draft
//! and goes to the provider, the thread shows its images when it opens again, each folds under
//! its "image ⌄" label, `thread_layout.image_display` changes how they show, and a large paste
//! becomes an attachment that reaches the agent.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use base64::Engine as _;
use gpui::{
    ClipboardItem, Entity, Image, ImageFormat, Modifiers, TestAppContext, VisualTestContext,
};
use serde_json::json;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{ContentBlock, ThreadId};
use trama_runtime::Prompt;

use crate::common::{Env, answer, bounds, shows, until};

const PNG: &[u8] = include_bytes!("../../assets/pasted-screenshot.png");

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn draft(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::draft_text)
}

/// The content of the last message of the last turn request to the fake provider.
fn last_sent(env: &Env) -> serde_json::Value {
    env.server
        .requests()
        .iter()
        .rev()
        .find(|request| request.path.starts_with("/v1/messages"))
        .map(|request| {
            let body = request.json();
            body["messages"].as_array().unwrap().last().unwrap()["content"].clone()
        })
        .unwrap_or_default()
}

/// A thread whose last prompt holds the image, sent from the runtime.
fn thread_with_image(env: &Env) -> (ThreadId, String) {
    env.server.reply(answer("Done."));
    env.server.reply(answer("A screenshot."));
    let thread = env.answered("Check the build");
    let runtime = env.runtime().clone();
    let image = env
        .tokio
        .block_on(env.host.spawn(async move {
            runtime
                .save_image(thread, PNG.to_vec(), "image/png")
                .await
                .unwrap()
        }))
        .unwrap();
    let asset = image.asset.clone();
    let runtime = env.runtime().clone();
    let prompt = Prompt::new(vec![
        ContentBlock::Text {
            text: "What is this?".to_owned(),
        },
        ContentBlock::Image(image),
    ]);
    let sent = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { runtime.prompt_thread(thread, prompt).await.unwrap() }),
        )
        .unwrap();
    let trama_runtime::Sent::Started(handle) = sent else {
        panic!("the prompt did not open a turn");
    };
    env.finish(handle);
    (thread, asset)
}

#[gpui::test]
fn a_pasted_image_shows_in_the_draft_and_goes_to_the_provider(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("Look:");
    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
        ImageFormat::Png,
        PNG.to_vec(),
    )));
    cx.simulate_keystrokes("cmd-v");
    until(cx, |cx| draft(&view, cx).contains("](asset://"));
    until(cx, |cx| shows(cx, "pasted-image".to_owned()));

    assert!(
        draft(&view, cx).starts_with("Look:\n![image](asset://"),
        "{}",
        draft(&view, cx)
    );
    env.server.reply(answer("A screenshot."));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    until(cx, |_| {
        last_sent(&env)
            .as_array()
            .is_some_and(|content| content.iter().any(|block| block["source"]["data"] == data))
    });
    assert_eq!(
        last_sent(&env)[0],
        json!({ "type": "text", "text": "Look:" })
    );
}

#[gpui::test]
fn a_thread_shows_its_images_when_it_opens_and_each_folds_under_its_label(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, asset) = thread_with_image(&env);
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "pasted-image".to_owned()));

    let source = format!("asset://{asset}");
    assert!(!view.read_with(cx, |view, _| view.image_folded(&source)));
    let toggle = bounds(cx, "image-toggle".to_owned()).center();
    cx.simulate_click(toggle, Modifiers::none());
    until(cx, |cx| !shows(cx, "pasted-image".to_owned()));
    assert!(view.read_with(cx, |view, _| view.image_folded(&source)));

    let toggle = bounds(cx, "image-toggle".to_owned()).center();
    cx.simulate_click(toggle, Modifiers::none());
    until(cx, |cx| shows(cx, "pasted-image".to_owned()));
}

#[gpui::test]
fn collapsed_images_show_only_their_label_until_unfolded(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, _) = thread_with_image(&env);
    fs::write(
        env.settings_file(),
        json!({ "thread_layout": { "image_display": "collapsed" } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "image-toggle".to_owned()));
    cx.run_until_parked();
    assert!(!shows(cx, "pasted-image".to_owned()));

    let toggle = bounds(cx, "image-toggle".to_owned()).center();
    cx.simulate_click(toggle, Modifiers::none());
    until(cx, |cx| shows(cx, "pasted-image".to_owned()));
}

#[gpui::test]
fn thumbnail_images_show_small(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, _) = thread_with_image(&env);
    fs::write(
        env.settings_file(),
        json!({ "thread_layout": { "image_display": "thumbnail" } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "image-thumbnail".to_owned()));

    assert!(!shows(cx, "pasted-image".to_owned()));
    assert!(bounds(cx, "image-thumbnail".to_owned()).size.width <= gpui::px(180.0));
}

#[gpui::test]
fn a_large_paste_becomes_an_attachment_that_reaches_the_agent(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    fs::write(
        env.settings_file(),
        json!({ "composer": { "paste_attachment_chars": 40 } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let log = "error: the build failed\nat line 12\nat line 40\n";

    cx.simulate_input("See the log");
    cx.write_to_clipboard(ClipboardItem::new_string(log.to_owned()));
    cx.simulate_keystrokes("cmd-v");
    until(cx, |cx| shows(cx, "attachment".to_owned()));

    let text = draft(&view, cx);
    assert!(
        text.starts_with("See the log\n[pasted-text.txt · 3 lines](attachment://"),
        "{text}"
    );
    assert!(!text.contains("the build failed"), "{text}");
    env.server.reply(answer("Read it."));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    let attached = format!("<attachment name=\"pasted-text.txt\">\n{log}\n</attachment>");
    until(cx, |_| {
        last_sent(&env)
            .as_array()
            .is_some_and(|content| content.iter().any(|block| block["text"] == attached))
    });
    // The transcript shows the attachment as its chip.
    until(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.document().text.contains("[pasted-text.txt · 3 lines]")
        })
    });
}

#[gpui::test]
fn a_small_paste_stays_text(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.write_to_clipboard(ClipboardItem::new_string("a short line".to_owned()));
    cx.simulate_keystrokes("cmd-v");
    until(cx, |cx| draft(&view, cx) == "a short line");

    assert!(!shows(cx, "attachment".to_owned()));
}

#[gpui::test]
fn a_dropped_image_file_goes_into_the_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let file = env.project().join("shot.png");
    fs::write(&file, PNG).unwrap();
    let notes = env.project().join("notes.txt");
    fs::write(&notes, "notes").unwrap();

    view.update_in(cx, |view, window, cx| {
        view.drop_paths(&[notes, file], window, cx);
    });
    until(cx, |cx| shows(cx, "pasted-image".to_owned()));

    let text = draft(&view, cx);
    assert!(text.starts_with("![image](asset://"), "{text}");
    assert_eq!(text.matches("](asset://").count(), 1, "{text}");
}
