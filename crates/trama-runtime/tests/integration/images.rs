//! Images and pasted text sent to a thread (L40): an image is kept as an asset of the thread,
//! goes inline to a model that reads images and as a note, with a notice to the person, to one
//! that does not; an attachment reaches the model as text; and the thread's images stay with it,
//! after a restart and in its forks.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;

use base64::Engine as _;
use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, opencode};
use serde_json::{Value, json};
use trama_core::{Attachment, ContentBlock, ImageBlock, ThreadId};
use trama_runtime::{ModelSpec, Prompt, RuntimeError, Sent, TurnEvent, TurnHandle};

/// A PNG's first bytes: what the asset holds does not matter to the runtime.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimage";

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A thread with one finished turn.
async fn thread(env: &Env, server: &TestServer) -> ThreadId {
    server.reply(answer("Hi."));
    let handle = env.start("Hello").await;
    let thread = handle.thread();
    finish(handle).await;
    thread
}

fn started(sent: Result<Sent, RuntimeError>) -> TurnHandle {
    match sent.unwrap() {
        Sent::Started(handle) => handle,
        Sent::Queued(_) => panic!("the prompt went to the queue"),
    }
}

fn with_image(image: ImageBlock) -> Prompt {
    Prompt::new(vec![
        ContentBlock::Text {
            text: "What is in it?".to_owned(),
        },
        ContentBlock::Image(image),
    ])
}

/// The content of the last message of the last request with messages, past the
/// `<checkout-path>` block.
fn last_message(server: &TestServer) -> Value {
    let requests = server.requests();
    let body = requests
        .iter()
        .rev()
        .map(common::Recorded::json)
        .find(|body| body["messages"].is_array())
        .unwrap();
    common::messages(&body).last().unwrap()["content"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_goes_inline_to_the_model_and_stays_with_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;

    let image = env
        .runtime
        .save_image(thread, PNG.to_vec(), "image/png")
        .await
        .unwrap();
    server.reply(answer("A screenshot."));
    let (_, outcome) = finish(started(
        env.runtime
            .prompt_thread(thread, with_image(image.clone()))
            .await,
    ))
    .await;

    assert_eq!(image.media_type, "image/png");
    assert_eq!(
        std::path::Path::new(&image.asset).extension(),
        Some("png".as_ref()),
        "{}",
        image.asset
    );
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    assert_eq!(
        last_message(&server),
        json!([
            { "type": "text", "text": "What is in it?" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } },
        ])
    );
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let record = transcript
        .turns
        .iter()
        .find(|record| record.turn.id == outcome.turn.id)
        .unwrap();
    assert!(
        record.messages[0]
            .content
            .contains(&ContentBlock::Image(image.clone()))
    );
    // A restarted runtime reads the thread's image back.
    let restarted = env.other_runtime(&server, |options| options).await;
    assert_eq!(restarted.image(thread, &image.asset).await.unwrap(), PNG);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_asset_name_that_leaves_the_thread_is_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;

    let read = env.runtime.image(thread, "../../settings.json").await;

    assert!(matches!(read, Err(RuntimeError::Asset { .. })), "{read:?}");
    let saved = env
        .runtime
        .save_image(thread, PNG.to_vec(), "text/plain")
        .await;
    assert!(
        matches!(saved, Err(RuntimeError::Asset { .. })),
        "{saved:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attachment_reaches_the_model_as_text() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;

    server.reply(answer("Read it."));
    finish(started(
        env.runtime
            .prompt_thread(
                thread,
                Prompt::new(vec![
                    ContentBlock::Text {
                        text: "See the log".to_owned(),
                    },
                    ContentBlock::Attachment(Attachment {
                        name: "pasted-text.txt".to_owned(),
                        text: "line 1\nline 2".to_owned(),
                    }),
                ]),
            )
            .await,
    ))
    .await;

    assert_eq!(
        last_message(&server),
        json!([
            { "type": "text", "text": "See the log" },
            { "type": "text", "text": "<attachment name=\"pasted-text.txt\">\nline 1\nline 2\n</attachment>" },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_keeps_the_images_of_its_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let image = env
        .runtime
        .save_image(thread, PNG.to_vec(), "image/png")
        .await
        .unwrap();
    server.reply(answer("Seen."));
    finish(started(
        env.runtime
            .prompt_thread(thread, with_image(image.clone()))
            .await,
    ))
    .await;

    let fork = env.runtime.fork_thread(thread, None).await.unwrap();

    assert_eq!(env.runtime.image(fork.id, &image.asset).await.unwrap(), PNG);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_with_an_unreadable_asset_directory_is_not_published() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let source = env.runtime.instance().thread_files(thread);
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("assets"), "not a directory").unwrap();

    let result = env.runtime.fork_thread(thread, None).await;

    assert!(matches!(result, Err(RuntimeError::ForkNotIsolated { .. })));
    let workspace = env
        .runtime
        .transcript(thread)
        .await
        .unwrap()
        .thread
        .workspace_id;
    assert_eq!(env.runtime.threads(workspace).await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_reads_only_text_gets_a_note_and_the_person_a_notice() {
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    server.always("GET", opencode::USAGE_PATH, opencode::usage_ok());
    for path in ["/models", "/v1/models"] {
        server.always("GET", path, opencode::listing(&["kimi-k2"]));
    }
    server.always(
        "GET",
        opencode::CATALOG_PATH,
        opencode::catalog(
            "opencode-go",
            "@ai-sdk/anthropic",
            json!({ "kimi-k2": opencode::catalog_model("kimi-k2", "Kimi") }),
        ),
    );
    let env = Env::with(&anthropic, |options| {
        options.with_env(common::without_agent(|name| {
            (name == "OPENCODE_GO_API_KEY").then(|| "sk-go".to_owned())
        }))
    })
    .await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "providers": { "opencode-go": {
            "base_url": server.base_url(),
            "usage_url": format!("{}{}", server.base_url(), opencode::USAGE_PATH),
            "catalog_url": format!("{}{}", server.base_url(), opencode::CATALOG_PATH),
        } } })
        .to_string(),
    )
    .unwrap();
    // The thread starts on the Anthropic, and the turn with the image goes to the other model.
    let checkout = env.runtime.open_workspace(env.project()).await.unwrap();
    anthropic.reply(answer("Hi."));
    let first = Prompt::text("Hello").with_model(ModelSpec::new("anthropic", "claude-opus-5-5"));
    let handle = env
        .runtime
        .start_thread(checkout.opened.checkout.id, first)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    let image = env
        .runtime
        .save_image(thread, PNG.to_vec(), "image/png")
        .await
        .unwrap();

    server.reply(answer("I can't see it."));
    let prompt = with_image(image).with_model(ModelSpec::new("opencode-go", "kimi-k2"));
    let (events, _) = finish(started(env.runtime.prompt_thread(thread, prompt).await)).await;

    assert!(
        events.contains(&TurnEvent::ImagesNotSent { count: 1 }),
        "{events:?}"
    );
    assert_eq!(
        last_message(&server),
        json!([
            { "type": "text", "text": "What is in it?" },
            { "type": "text", "text": trama_llm::IMAGE_NOT_SENT },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_whose_file_is_gone_goes_as_a_note() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let image = env
        .runtime
        .save_image(thread, PNG.to_vec(), "image/png")
        .await
        .unwrap();
    fs::remove_dir_all(env.runtime.instance().thread_files(thread)).unwrap();

    server.reply(answer("Nothing there."));
    finish(started(
        env.runtime.prompt_thread(thread, with_image(image)).await,
    ))
    .await;

    assert_eq!(
        last_message(&server)[1],
        json!({ "type": "text", "text": trama_runtime::IMAGE_UNREADABLE })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_agent_gets_the_image_as_a_link_and_the_attachment_as_text() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let thread = thread(&env, &server).await;
    let image = env
        .runtime
        .save_image(thread, PNG.to_vec(), "image/png")
        .await
        .unwrap();

    let prompt = Prompt::new(vec![
        ContentBlock::Text {
            text: "Compare".to_owned(),
        },
        ContentBlock::Image(image.clone()),
        ContentBlock::Image(ImageBlock {
            asset: "../../outside.png".to_owned(),
            ..image.clone()
        }),
        ContentBlock::Attachment(Attachment {
            name: "pasted-text.txt".to_owned(),
            text: "log".to_owned(),
        }),
    ])
    .with_model(ModelSpec::new("claude-agent", "default"));
    finish(started(env.runtime.prompt_thread(thread, prompt).await)).await;

    let sent = json!(fake.params("session/prompt"));
    let blocks = sent[0]["prompt"].as_array().unwrap();
    let texts: Vec<&str> = blocks
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect();
    assert!(
        texts.iter().any(|text| text
            .ends_with("Compare\n\n<attachment name=\"pasted-text.txt\">\nlog\n</attachment>")),
        "{texts:?}"
    );
    let file = env
        .runtime
        .instance()
        .thread_files(thread)
        .join("assets")
        .join(&image.asset);
    let link = json!({ "type": "resource_link", "name": image.asset,
                       "uri": format!("file://{}", file.display()) });
    assert!(blocks.contains(&link), "{blocks:?}");
    assert_eq!(
        blocks
            .iter()
            .filter(|block| block["type"] == "resource_link")
            .count(),
        1
    );
}
