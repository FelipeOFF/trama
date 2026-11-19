// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

fn markdown(html: &str) -> String {
    convert(html, None).unwrap()
}

#[test]
fn headings_and_paragraphs_become_blocks_with_collapsed_whitespace() {
    assert_eq!(
        markdown(
            "<h1>Título</h1>\n<p>Um   parágrafo\n   em duas linhas.</p><p>Outro.<br>Linha nova.</p>\
             <h3> Seção </h3><div>fim</div>"
        ),
        "# Título\n\nUm parágrafo em duas linhas.\n\nOutro.\nLinha nova.\n\n### Seção\n\nfim\n"
    );
}

#[test]
fn emphasis_code_and_rules_get_their_marks() {
    assert_eq!(
        markdown(
            "<p><b>forte</b> <em> leve</em> <code>x()</code> <del>velho</del></p><hr><p>depois</p>"
        ),
        "**forte** *leve* `x()` ~~velho~~\n\n---\n\ndepois\n"
    );
}

#[test]
fn links_and_images_become_absolute_from_the_page_address() {
    let base = Url::parse("https://exemplo.com/docs/guia.html").unwrap();

    let converted = convert(
        "<p>Veja <a href=\"api.html\">a API</a>, <a href=\"#topo\">o topo</a>, \
         <a href=\"javascript:void(0)\">nada</a> e <a>sem destino</a>.</p>\
         <img src=\"/logo.png\" alt=\"Logo\"><img src=\"data:image/png;base64,AAAA\" alt=\"embutida\">\
         <img src=\"data:x\">",
        Some(&base),
    ).unwrap();

    assert_eq!(
        converted,
        "Veja [a API](https://exemplo.com/docs/api.html), o topo, nada e sem destino.\n\n\
         ![Logo](https://exemplo.com/logo.png)embutida\n"
    );
    assert_eq!(
        markdown("<a href=\"api.html\">relativo</a>"),
        "[relativo](api.html)\n"
    );
}

#[test]
fn lists_nest_and_number_their_items() {
    assert_eq!(
        markdown(
            "<ul><li>um</li><li>dois<ul><li>dois e meio</li></ul></li><li><p>três</p><p>mais</p>\
             </ul><ol start=\"3\"><li>c<li>d</ol>"
        ),
        "- um\n- dois\n  - dois e meio\n- três\n\n  mais\n\n3. c\n4. d\n"
    );
}

#[test]
fn quotes_and_code_blocks_keep_their_lines() {
    assert_eq!(
        markdown(
            "<blockquote><p>citado</p><p>de novo</p></blockquote>\
             <pre><code class=\"language-rust\">fn main() {\n    a &lt; b;\n}\n</code></pre>\
             <pre>\nsem fim de linha</pre><ul><li>item<pre>dentro\nda lista</pre></li></ul>"
        ),
        "> citado\n>\n> de novo\n\n```rust\nfn main() {\n    a < b;\n}\n```\n\n```\nsem fim de \
         linha\n```\n\n- item\n\n  ```\n  dentro\n  da lista\n  ```\n"
    );
}

#[test]
fn a_line_break_in_a_code_block_stays_a_line_break() {
    assert_eq!(markdown("<pre>a<br>b</pre>"), "```\na\nb\n```\n");
}

#[test]
fn tables_become_pipe_tables_with_a_header_separator() {
    assert_eq!(
        markdown(
            "<table><tr><th>Nome</th><th>Idade</th></tr>\n<tr><td>Ana</td><td><p>30</p></td>\
             <tr><td>Bia<td></table><p>depois</p><td>solta</td>"
        ),
        "| Nome | Idade |\n| --- | --- |\n| Ana | 30 |\n| Bia | |\n\ndepois\n\nsolta\n"
    );
}

#[test]
fn what_is_not_content_disappears() {
    assert_eq!(
        markdown(
            "<html><head><title>T</title><meta charset=\"utf-8\"><style>p{}</style></head>\
             <body><script>alert('<p>')</script><svg><path d=\"M0\"/><text>x</text></svg>\
             <noscript>ligue o JS</noscript><button>Copiar</button><img alt=\"\">\
             <p>conteúdo</p></body></html>"
        ),
        "conteúdo\n"
    );
    assert_eq!(markdown("<script>só script</script>"), "");
}

#[test]
fn tags_closed_out_of_order_or_never_closed_still_convert() {
    assert_eq!(
        markdown("<div><p>um<p>dois</div><b>sem fim"),
        "um\n\ndois\n\n**sem fim**\n"
    );
    assert_eq!(markdown("</p>só</span>texto</li>"), "sótexto\n");
    assert_eq!(
        markdown("<dl><dt>termo<dd>definição</dl>"),
        "termo\n\ndefinição\n"
    );
}

#[test]
fn optional_head_closing_does_not_hide_the_body() {
    for body in [
        "<body><p>conteúdo</p></body>",
        "<p>conteúdo</p>",
        "conteúdo",
    ] {
        assert_eq!(
            markdown(&format!("<html><head><title>T</title>{body}</html>")),
            "conteúdo\n"
        );
    }
    assert_eq!(
        markdown("<head><meta charset=utf-8><hr><p>fim</p>"),
        "---\n\nfim\n"
    );
}

#[test]
fn a_raw_text_close_requires_the_whole_element_name() {
    assert_eq!(
        markdown("<script>const x = '</scripture><script>';</script><p>conteúdo</p>"),
        "conteúdo\n"
    );
    assert_eq!(
        markdown("<style>a::after { content: '</stylesheet><style>' }</STYLE ><p>fim</p>"),
        "fim\n"
    );
}

#[test]
fn ordered_list_numbers_do_not_overflow() {
    assert_eq!(
        markdown("<ol start=18446744073709551615><li>a<li>b</ol>"),
        "18446744073709551615. a\n18446744073709551615. b\n"
    );
}

#[test]
fn html_expansion_is_bounded_before_pagination() {
    let nested = "<blockquote>x".repeat(800) + &"</blockquote>".repeat(800);
    assert!(
        convert(&nested, None)
            .unwrap_err()
            .contains("128 nested elements")
    );
    for body in [
        "x<br>".repeat(20_000),
        format!("<pre>{}</pre>", "x\n".repeat(20_000)),
    ] {
        let html = "<blockquote>".repeat(64) + &body + &"</blockquote>".repeat(64);
        assert!(html.len() < 512 * 1024);
        assert!(
            convert(&html, None)
                .unwrap_err()
                .contains("2 MiB of Markdown")
        );
    }
    let ordinary = "<blockquote>".repeat(64) + "texto" + &"</blockquote>".repeat(64);
    assert_eq!(markdown(&ordinary), "> ".repeat(64) + "texto\n");
}
