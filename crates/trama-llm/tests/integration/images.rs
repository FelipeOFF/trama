//! The images and attachments of a message in the request of each API (L40): an image read from
//! its asset goes inline in base64, an attachment goes as text, and an image whose bytes are
//! missing goes as a note.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::opencode::{CATALOG_PATH, USAGE_PATH, catalog, catalog_model, listing, usage_ok, zen};
use common::{Reply, TestServer, blocks, collect};
use serde_json::{Value, json};
use trama_core::{Attachment, ContentBlock, ImageBlock, Role};
use trama_llm::{CancellationToken, Provider, Request};

const DATA: &str = "iVBORw0KGgo=";

fn prompt() -> Vec<ContentBlock> {
    vec![
        ContentBlock::Text {
            text: "Look".to_owned(),
        },
        ContentBlock::Image(ImageBlock {
            asset: "shot.png".to_owned(),
            media_type: "image/png".to_owned(),
            data: Some(DATA.to_owned()),
        }),
        // An attachment the runtime did not keep goes with its text.
        ContentBlock::Attachment(Attachment::new("pasted-text.txt", "a\nb")),
    ]
}

const ATTACHED: &str = "<attachment name=\"pasted-text.txt\">\na\nb\n</attachment>";

/// The body of the request the provider sends for one message of the person with `content`.
async fn sent(server: &TestServer, provider: &dyn Provider, model: &str) -> Value {
    server.reply(Reply::json(400, json!({})));
    let request = Request::new(model, vec![blocks(Role::User, prompt())], 1024);
    collect(provider.stream(request, CancellationToken::new())).await;
    server.requests().last().unwrap().json()
}

#[tokio::test]
async fn the_messages_api_gets_the_image_as_a_base64_source() {
    let server = TestServer::start().await;
    let provider = common::anthropic::provider(&server);

    let body = sent(&server, &provider, common::anthropic::MODEL).await;

    assert_eq!(
        body["messages"][0]["content"],
        json!([
            { "type": "text", "text": "Look" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": DATA } },
            { "type": "text", "text": ATTACHED },
        ])
    );
}

#[tokio::test]
async fn the_responses_api_gets_the_image_as_an_input_image() {
    let server = TestServer::start().await;
    let provider = common::openai::provider(&server);

    let body = sent(&server, &provider, "gpt-5.5").await;

    assert_eq!(
        body["input"],
        json!([
            { "type": "message", "role": "user", "content": "Look" },
            { "type": "message", "role": "user", "content": [
                { "type": "input_image", "image_url": format!("data:image/png;base64,{DATA}") },
            ] },
            { "type": "message", "role": "user", "content": ATTACHED },
        ])
    );
}

#[tokio::test]
async fn the_chat_completions_api_gets_the_text_and_the_image_as_parts() {
    let server = TestServer::start().await;
    let provider = common::chat::provider(&server);

    let body = sent(&server, &provider, common::chat::MODEL).await;

    assert_eq!(
        body["messages"],
        json!([{ "role": "user", "content": [
            { "type": "text", "text": "Look" },
            { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{DATA}") } },
            { "type": "text", "text": ATTACHED },
        ] }])
    );
}

#[tokio::test]
async fn the_gemini_api_gets_the_image_as_inline_data() {
    let server = TestServer::start().await;
    let provider = common::gemini::provider(&server);

    let body = sent(&server, &provider, common::gemini::MODEL).await;

    assert_eq!(
        body["contents"][0]["parts"],
        json!([
            { "text": "Look" },
            { "inlineData": { "mimeType": "image/png", "data": DATA } },
            { "text": ATTACHED },
        ])
    );
}

#[tokio::test]
async fn an_image_without_its_bytes_goes_as_a_note() {
    let server = TestServer::start().await;
    let provider = common::anthropic::provider(&server);
    server.reply(Reply::json(400, json!({})));
    let image = ContentBlock::Image(ImageBlock {
        asset: "gone.png".to_owned(),
        media_type: "image/png".to_owned(),
        data: None,
    });
    let request = Request::new(
        common::anthropic::MODEL,
        vec![blocks(Role::User, vec![image])],
        1024,
    );

    collect(provider.stream(request, CancellationToken::new())).await;

    let body = server.requests()[0].json();
    assert_eq!(
        body["messages"][0]["content"],
        json!([{ "type": "text", "text": trama_llm::IMAGE_NOT_SENT }])
    );
}

#[tokio::test]
async fn a_catalog_model_takes_images_only_when_its_input_lists_them() {
    let server = TestServer::start().await;
    let mut seeing = catalog_model("kimi-k2-vision", "Kimi Vision");
    seeing["modalities"]["input"] = json!(["text", "image"]);
    server.always("GET", USAGE_PATH, usage_ok());
    server.always("GET", "/v1/models", listing(&["kimi-k2", "kimi-k2-vision"]));
    server.always(
        "GET",
        CATALOG_PATH,
        catalog(
            "opencode",
            "@ai-sdk/openai-compatible",
            json!({ "kimi-k2": catalog_model("kimi-k2", "Kimi"), "kimi-k2-vision": seeing }),
        ),
    );

    let models = zen(&server).models().await.unwrap();

    let images: Vec<(&str, bool)> = models
        .iter()
        .map(|model| (model.id.as_str(), model.images))
        .collect();
    assert_eq!(images, [("kimi-k2", false), ("kimi-k2-vision", true)]);
}
