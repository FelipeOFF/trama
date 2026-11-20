use rmcp::model::{AudioContent, EmbeddedResource, Resource};
use serde_json::json;

use super::*;

fn result(value: serde_json::Value) -> CallToolResult {
    serde_json::from_value(value).unwrap()
}

fn image(bytes: &[u8], mime: &str) -> ContentBlock {
    ContentBlock::image(STANDARD.encode(bytes), mime)
}

#[test]
fn os_textos_vao_juntos_num_cercado_so() {
    let dir = tempfile::tempdir().unwrap();
    let rendered = render(
        result(json!({"content": [
            {"type": "text", "text": "um"},
            {"type": "resource", "resource": {"uri": "file:///a", "text": "dois"}},
        ]})),
        dir.path(),
    );

    assert_eq!(rendered, Invoked::ok("```\num\ndois\n```"));
}

#[test]
fn o_que_nao_e_texto_nem_imagem_vira_uma_nota() {
    let dir = tempfile::tempdir().unwrap();
    let mut call = CallToolResult::success(vec![
        ContentBlock::Audio(AudioContent::new("AAAA", "audio/wav")),
        ContentBlock::Resource(EmbeddedResource::new(
            ResourceContents::BlobResourceContents {
                uri: "file:///b.bin".to_owned(),
                mime_type: None,
                blob: "AAAA".to_owned(),
                meta: None,
            },
        )),
        ContentBlock::ResourceLink(Resource::new("file:///c", "c")),
    ]);
    call.is_error = None;

    let rendered = render(call, dir.path());

    assert_eq!(
        rendered,
        Invoked::ok(
            "[The result has audio/wav audio, which was left out.]\n\n\
             [The result has the binary resource `file:///b.bin`, which was left out.]\n\n\
             [The result links the resource `file:///c`.]"
        )
    );
}

#[test]
fn sem_conteudo_o_resultado_diz_que_veio_vazio() {
    let dir = tempfile::tempdir().unwrap();

    let rendered = render(result(json!({"content": []})), dir.path());

    assert_eq!(rendered, Invoked::ok("The MCP tool returned no content."));
}

#[test]
fn mais_de_dezesseis_imagens_recusam_o_resultado() {
    let dir = tempfile::tempdir().unwrap();
    let images = (0..=MAX_IMAGES)
        .map(|_| image(b"png", "image/png"))
        .collect();

    let rendered = render(CallToolResult::success(images), dir.path());

    assert_eq!(
        rendered,
        Invoked::error("MCP result contains more than 16 images, so none was kept.")
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn imagens_acima_de_32_mib_somadas_recusam_o_resultado() {
    let dir = tempfile::tempdir().unwrap();
    let half = vec![0_u8; MAX_IMAGE_BYTES / 2 + 1];

    let rendered = render(
        CallToolResult::success(vec![image(&half, "image/png"), image(&half, "image/png")]),
        dir.path(),
    );

    assert_eq!(
        rendered,
        Invoked::error("MCP result images add up to more than 32 MiB, so none was kept.")
    );
}

#[test]
fn uma_imagem_que_nao_e_base64_recusa_o_resultado() {
    let dir = tempfile::tempdir().unwrap();

    let rendered = render(
        CallToolResult::success(vec![ContentBlock::image("não é base64", "image/png")]),
        dir.path(),
    );

    assert_eq!(
        rendered,
        Invoked::error("MCP image block is not valid base64.")
    );
}

#[test]
fn uma_imagem_que_nao_pode_ser_gravada_recusa_o_resultado() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("arquivo");
    fs::write(&blocked, "").unwrap();

    let rendered = render(
        CallToolResult::success(vec![image(b"png", "image/png")]),
        &blocked.join("imagens"),
    );

    assert!(rendered.is_error);
    assert!(
        rendered.content.starts_with("MCP image was not saved: "),
        "{}",
        rendered.content
    );
}

#[test]
fn a_extensao_sai_do_tipo_mime() {
    assert_eq!(extension("image/png", "img"), "png");
    assert_eq!(extension("image/jpeg", "img"), "jpg");
    assert_eq!(extension("image/svg+xml", "img"), "svg");
    assert_eq!(extension("image/WEBP; q=1", "img"), "webp");
    assert_eq!(extension("imagem", "img"), "img");
    assert_eq!(extension("image/x.y", "img"), "img");
}
