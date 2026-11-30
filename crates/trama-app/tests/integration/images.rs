//! Images and pasted text in the composer (L40, image 8), in the GPUI test context with the
//! runtime inside the app over the fake provider: a pasted or dropped image shows in the draft
//! and goes to the provider, the thread shows its images when it opens again, each folds under
//! its "image ⌄" label, `thread_layout.image_display` changes how they show, and a large paste
//! becomes an attachment whose URI reaches the agent.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use base64::Engine as _;
use gpui::{
    ClipboardItem, Entity, ExternalPaths, FileDropEvent, Image, ImageFormat, Modifiers,
    TestAppContext, VisualTestContext,
};
use serde_json::json;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{ContentBlock, ThreadId};
use trama_runtime::{ModelSpec, Prompt};

use crate::common::{Env, answer, bounds, loaded, server::Reply, shows, until};

const PNG: &[u8] = include_bytes!("../../assets/pasted-screenshot.png");

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    until(cx, |cx| {
        loaded(window, cx) && shows(cx, format!("thread-{thread}"))
    });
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
        .and_then(|request| {
            let body = request.json();
            body["messages"]
                .as_array()?
                .iter()
                .rev()
                .find_map(|message| {
                    let content = message["content"].as_array()?;
                    let is_prompt = message["role"] == "user"
                        && content.iter().any(|block| {
                            !block["text"]
                                .as_str()
                                .is_some_and(|text| text.starts_with("<checkout-path>"))
                        });
                    is_prompt.then(|| message["content"].clone())
                })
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
fn a_large_paste_becomes_an_attachment_whose_uri_reaches_the_agent(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    env.server.reply(answer("Done."));
    let other = env.answered("Another thread");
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
    open_thread(&window, other, cx);
    let view = open_thread(&window, thread, cx);
    assert_eq!(draft(&view, cx), text);
    env.server.reply(answer("Read it."));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    // The agent gets the attachment's URI, and reads it with `read_file` when it needs it (L46).
    let reference = |content: &serde_json::Value| {
        content.as_array().and_then(|content| {
            content.iter().find_map(|block| {
                block["text"]
                    .as_str()
                    .filter(|text| {
                        text.starts_with(
                            "<attachment name=\"pasted-text.txt\" lines=\"3\" \
                             uri=\"attachment://",
                        ) && !text.contains("the build failed")
                    })
                    .map(str::to_owned)
            })
        })
    };
    until(cx, |_| reference(&last_sent(&env)).is_some());
    let attached = reference(&last_sent(&env)).unwrap();
    // The transcript shows the attachment as its chip.
    // The reread transcript has both prompts, not only the live turn's text.
    until(cx, |cx| {
        view.read_with(cx, |view, _| {
            let document = view.document();
            document.text.ends_with("Read it.") && document.prompts.len() == 2
        })
    });
    let end = view.read_with(cx, |view, _| {
        view.document().prompts[1].range.start + "See the log".len()
    });
    view.update_in(cx, |view, window, cx| view.move_caret_to(end, window, cx));
    cx.simulate_keystrokes("space");
    cx.simulate_input("again");
    until(cx, |cx| shows(cx, "edit-warning".to_owned()));
    let edited = view.read_with(cx, ThreadView::edited_text).unwrap();
    assert!(edited.starts_with("See the log again\n"), "{edited:?}");
    env.server.reply(answer("Read the edit."));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.document().text.ends_with("Read the edit.")
        })
    });
    let content = last_sent(&env);
    assert_eq!(content[0]["text"], "See the log again", "{content}");
    assert_eq!(content[1]["text"], attached, "{content}");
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
fn a_dropped_image_file_goes_into_the_draft_and_to_the_provider(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let file = env.dir.path().join("shot.png");
    fs::write(&file, PNG).unwrap();
    let notes = env.dir.path().join("notes.txt");
    fs::write(&notes, "notes").unwrap();

    let position = bounds(cx, "transcript-editor".to_owned()).center();
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([notes, file].into_iter().collect()),
    });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.simulate_event(FileDropEvent::Ended);
    until(cx, |cx| shows(cx, "pasted-image".to_owned()));

    let text = draft(&view, cx);
    assert!(text.starts_with("![image](asset://"), "{text}");
    assert_eq!(text.matches("](asset://").count(), 1, "{text}");
    env.server.reply(answer("I see it."));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    until(cx, |cx| {
        view.read_with(cx, |view, _| view.document().text.ends_with("I see it."))
    });
    assert_eq!(last_sent(&env)[0]["source"]["data"], data);
}

#[gpui::test]
fn sending_during_an_image_import_waits_for_the_asset(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let file = env.dir.path().join("shot.png");
    fs::write(&file, PNG).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    cx.simulate_input("Look at this:");
    env.server.reply(answer("I see it."));

    view.update_in(cx, |view, window, cx| {
        view.drop_paths(&[file], window, cx);
        view.send(window, cx);
    });

    until(cx, |cx| {
        view.read_with(cx, |view, _| view.document().text.ends_with("I see it."))
    });
    assert_eq!(last_sent(&env)[0]["text"], "Look at this:");
    assert_eq!(last_sent(&env)[1]["source"]["data"], data);
}

#[gpui::test]
fn identical_images_fold_independently(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    fs::write(
        env.settings_file(),
        json!({ "thread_layout": { "image_display": "thumbnail" } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
        ImageFormat::Png,
        PNG.to_vec(),
    )));
    cx.simulate_keystrokes("cmd-v");
    until(cx, |cx| draft(&view, cx).matches("](asset://").count() == 1);
    cx.simulate_keystrokes("cmd-v");
    until(cx, |cx| shows(cx, "image-thumbnail-2".to_owned()));

    let second = bounds(cx, "image-toggle-2".to_owned()).center();
    cx.simulate_click(second, Modifiers::none());
    until(cx, |cx| !shows(cx, "image-thumbnail-2".to_owned()));
    assert!(shows(cx, "image-thumbnail".to_owned()));
}

#[gpui::test]
fn a_model_that_reads_only_text_shows_an_image_notice(cx: &mut TestAppContext) {
    let env = Env::with(|options| options.with_env_vars([("OPENROUTER_API_KEY", "sk-test")]));
    env.server.always(
        "GET",
        "/openrouter/models",
        Reply::json(
            200,
            json!({ "data": [{
            "id": "text-only", "architecture": { "input_modalities": ["text"] }
        }] }),
        ),
    );
    let reply = || {
        Reply::sse(concat!(
            "data: {\"id\":\"chat\",\"model\":\"text-only\",\"choices\":[{\"index\":0,",
            "\"delta\":{\"role\":\"assistant\",\"content\":\"Done.\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chat\",\"model\":\"text-only\",\"choices\":[{\"index\":0,",
            "\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ))
    };
    fs::write(env.settings_file(), json!({
        "providers": { "openrouter": { "base_url": format!("{}/openrouter", env.server.base_url()) } }
    }).to_string()).unwrap();
    env.server.reply(reply());
    let handle = env.start_prompt(
        env.project(),
        Prompt::text("Check the build").with_model(ModelSpec::new("openrouter", "text-only")),
    );
    let thread = handle.thread();
    env.finish(handle);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
        ImageFormat::Png,
        PNG.to_vec(),
    )));
    cx.simulate_keystrokes("cmd-v");
    until(cx, |cx| draft(&view, cx).contains("](asset://"));

    env.server.reply(reply());
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    until(cx, |_| {
        env.server.requests().iter().any(|request| {
            request.path.ends_with("/chat/completions")
                && request.json()["messages"]
                    .to_string()
                    .contains("this model does not accept images")
        })
    });
    until(cx, |cx| !crate::common::running(&view, cx));

    // The notice is recorded with the turn: it is back when the thread opens again.
    let other = env.without_project();
    open_thread(&window, other, cx);
    until(cx, |cx| !shows(cx, "thread-notice".to_owned()));
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
}
