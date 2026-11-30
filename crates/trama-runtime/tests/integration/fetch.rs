//! O `fetch` pela API do runtime: o modelo pede uma URL num turno, e o teste lê o resultado que o
//! request seguinte leva de volta a ele. As páginas vêm do servidor local dos testes, em
//! `127.0.0.1`, que o `fetch` não bloqueia (H13); nenhum teste sai para a internet.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::server::{Ending, Piece};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::json;
use trama_core::{StopReason, TurnState};

/// O resultado que o modelo recebe de uma chamada.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    content: String,
    is_error: bool,
}

impl Answer {
    fn ok(content: &str) -> Self {
        Self {
            content: content.to_owned(),
            is_error: false,
        }
    }

    /// Falha se a chamada não falhou ou se o motivo não cita `expected`.
    fn assert_error_mentions(&self, expected: &str) {
        assert!(self.is_error, "a chamada não falhou: {self:?}");
        assert!(self.content.contains(expected), "{self:?}");
    }
}

/// Um servidor que faz o papel do provider e dos sites, e uma instância que fala com ele.
struct Web {
    server: TestServer,
    env: Env,
}

impl Web {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self { server, env }
    }

    /// O endereço de `path` no servidor.
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.server.base_url())
    }

    /// Serve `reply` em `path` em todo GET.
    fn page(&self, path: &str, reply: Reply) {
        self.server.always("GET", path, reply);
    }

    /// Roda um turno em que o modelo busca `url`, e devolve o resultado.
    async fn fetch(&self, url: &str) -> Answer {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", "fetch", &json!({ "url": url }))
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (_, outcome) = finish(self.env.start("Busque a página").await).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        let request = self.server.requests().last().unwrap().json();
        let messages = common::messages(&request);
        let result = &messages[2]["content"][0];
        assert_eq!(result["tool_use_id"], "toolu_1");
        Answer {
            content: result["content"].as_str().unwrap().to_owned(),
            is_error: result["is_error"].as_bool().unwrap(),
        }
    }
}

/// Uma resposta 200 com este tipo e este corpo.
fn reply(content_type: &str, body: &str) -> Reply {
    let mut reply = Reply::text(200, body);
    reply.headers = vec![("content-type".to_owned(), content_type.to_owned())];
    reply
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_reads_a_page_as_markdown_with_absolute_links() {
    let web = Web::new().await;
    web.page(
        "/docs/guia.html",
        reply(
            "text/html; charset=utf-8",
            "<html><head><title>Guia</title></head><body><h1>Guia</h1>\
             <p>Leia <a href=\"api.html\">a API</a>.</p></body></html>",
        ),
    );

    let answer = web.fetch(&web.url("/docs/guia.html")).await;

    assert_eq!(
        answer,
        Answer::ok(&format!(
            "# Guia\n\nLeia [a API]({}).\n",
            web.url("/docs/api.html")
        ))
    );
    // The runtime's listing of the provider's models reaches the same server at any moment.
    let fetched = web.server.fixed_requests();
    let page = fetched
        .iter()
        .find(|request| request.path == "/docs/guia.html")
        .unwrap();
    let agent = page.header("user-agent").unwrap();
    assert!(agent.starts_with("Mozilla/5.0"), "{agent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_follows_redirects_to_the_final_page() {
    let web = Web::new().await;
    web.page(
        "/antiga",
        Reply::text(302, "").header("location", "/nova/pagina.html"),
    );
    web.page(
        "/nova/pagina.html",
        reply("text/html", "<p>Chegou. <a href=\"irma.html\">Irmã</a></p>"),
    );

    let answer = web.fetch(&web.url("/antiga")).await;

    assert_eq!(
        answer,
        Answer::ok(&format!("Chegou. [Irmã]({})\n", web.url("/nova/irma.html")))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_keeps_body_text_with_optional_head_close_and_script_end_prefixes() {
    let web = Web::new().await;
    web.page(
        "/html",
        reply(
            "text/html",
            "<html><head><title>T</title><body><script>const x = '</scripture><script>';</script>\
         <p>conteúdo</p><ol start=18446744073709551615><li>a<li>b</ol></body></html>",
        ),
    );

    assert_eq!(
        web.fetch(&web.url("/html")).await,
        Answer::ok("conteúdo\n\n18446744073709551615. a\n18446744073709551615. b\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_reports_excessive_html_expansion_as_a_tool_error() {
    let web = Web::new().await;
    let html = "<blockquote>x".repeat(800) + &"</blockquote>".repeat(800);
    web.page("/deep", reply("text/html", &html));
    web.fetch(&web.url("/deep"))
        .await
        .assert_error_mentions("128 nested elements");
    let html = "<blockquote>".repeat(64) + &"x<br>".repeat(20_000) + &"</blockquote>".repeat(64);
    web.page("/expanded", reply("text/html", &html));
    web.fetch(&web.url("/expanded"))
        .await
        .assert_error_mentions("2 MiB of Markdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_reads_text_and_json_as_they_come() {
    let web = Web::new().await;
    web.page("/notas.txt", reply("text/plain", "linha 1\n  linha 2\n"));
    web.page("/dados", Reply::json(200, json!({ "a": 1 })));
    web.page("/app.js", reply("application/javascript", "let a = 1;\n"));
    web.page("/vazia", reply("text/html", "<script>só</script>"));

    let text = web.fetch(&web.url("/notas.txt")).await;
    let data = web.fetch(&web.url("/dados")).await;
    let script = web.fetch(&web.url("/app.js")).await;
    let empty = web.fetch(&web.url("/vazia")).await;

    assert_eq!(text, Answer::ok("linha 1\n  linha 2\n"));
    assert_eq!(data, Answer::ok("```json\n{\"a\":1}\n```\n"));
    assert_eq!(script, Answer::ok("let a = 1;\n"));
    assert_eq!(
        empty,
        Answer::ok(&format!("`{}` has no text content.", web.url("/vazia")))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_puts_https_in_front_of_an_address_without_a_scheme() {
    let web = Web::new().await;
    // Uma porta sem ninguém ouvindo recusa a conexão na hora, com o endereço completo no erro.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("{}/pagina", closed.local_addr().unwrap());
    drop(closed);

    let answer = web.fetch(&address).await;

    answer.assert_error_mentions(&format!("`https://{address}` cannot be fetched"));
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_refuses_a_response_larger_than_512_kib() {
    let web = Web::new().await;
    let limit = 512 * 1024;
    web.page(
        "/limite.txt",
        reply("text/plain", &"a".repeat(limit)).in_pieces(64 * 1024),
    );
    web.page(
        "/grande.txt",
        reply("text/plain", &"a".repeat(limit + 1)).in_pieces(64 * 1024),
    );

    let at_the_limit = web.fetch(&web.url("/limite.txt")).await;
    let too_large = web.fetch(&web.url("/grande.txt")).await;

    assert!(!at_the_limit.is_error, "{:?}", &at_the_limit.content[..80]);
    assert!(
        at_the_limit.content.contains("in 32 pages; this is page 1"),
        "{}",
        &at_the_limit.content[at_the_limit.content.len() - 200..]
    );
    too_large.assert_error_mentions("larger than 512 KiB");
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_explains_what_it_cannot_read() {
    let web = Web::new().await;
    web.page("/sumiu", Reply::text(404, "não achei"));
    let mut untyped = Reply::text(200, "sem tipo");
    untyped.headers.clear();
    web.page("/sem-tipo", untyped);
    web.page(
        "/imagem.png",
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "image/png".to_owned())],
            body: vec![Piece::Bytes(vec![0x89, b'P', b'N', b'G', 0, 0xff])],
            ending: Ending::Finish,
        },
    );
    web.page(
        "/cortada",
        reply("text/plain", "começo").ending(Ending::Cut),
    );

    let missing = web.fetch(&web.url("/sumiu")).await;
    let without_type = web.fetch(&web.url("/sem-tipo")).await;
    let image = web.fetch(&web.url("/imagem.png")).await;
    let cut = web.fetch(&web.url("/cortada")).await;
    let empty = web.fetch("  ").await;
    let other_scheme = web.fetch("ftp://exemplo.com/arquivo").await;
    let invalid = web.fetch("http://[nao-fecha").await;

    missing.assert_error_mentions("HTTP 404 Not Found");
    without_type.assert_error_mentions("without a Content-Type header");
    image.assert_error_mentions("`image/png`, which is not text");
    cut.assert_error_mentions("broke off");
    empty.assert_error_mentions("The URL is empty");
    other_scheme.assert_error_mentions("not an http or https URL");
    invalid.assert_error_mentions("is not a valid URL");
}
