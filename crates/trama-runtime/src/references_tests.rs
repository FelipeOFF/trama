use std::path::Path;

use trama_core::{CheckoutId, ContentBlock};

use super::*;

fn cited(text: &str) -> Vec<(String, String)> {
    cited_of(text, &["fake"])
}

fn cited_of(text: &str, servers: &[&str]) -> Vec<(String, String)> {
    mentions(
        &[ContentBlock::Text {
            text: text.to_owned(),
        }],
        servers,
    )
    .into_iter()
    .map(|mention| (mention.server, mention.uri))
    .collect()
}

#[test]
fn um_resource_citado_sai_com_o_servidor_e_o_uri() {
    assert_eq!(
        cited("Resuma @fake:file:///notas.md por favor"),
        [("fake".to_owned(), "file:///notas.md".to_owned())]
    );
}

#[test]
fn o_arroba_abre_referencia_no_inicio_de_uma_linha_ou_depois_de_um_espaco() {
    for text in [
        "@fake:file:///a.md",
        "Leia\n@fake:file:///a.md",
        "Leia\t@fake:file:///a.md",
    ] {
        assert_eq!(
            cited(text),
            [("fake".to_owned(), "file:///a.md".to_owned())],
            "{text:?}"
        );
    }
}

#[test]
fn um_arroba_que_nao_aponta_um_resource_segue_literal() {
    for text in [
        "maria@fake:file:///a.md",
        "@fake:notas",
        "@fake",
        "@:file:///a.md",
        "@fake:1x://a",
        "@fake:://a",
        "@fake:fi le://a",
        "@ fake:file:///a.md",
    ] {
        assert_eq!(cited(text), [], "{text:?}");
    }
}

#[test]
fn a_pontuacao_do_fim_da_frase_fica_fora_do_uri() {
    assert_eq!(
        cited("(veja @fake:file:///a.md). E @fake:repo://b-c+d.e/x,"),
        [
            ("fake".to_owned(), "file:///a.md".to_owned()),
            ("fake".to_owned(), "repo://b-c+d.e/x".to_owned()),
        ]
    );
}

#[test]
fn cada_resource_entra_uma_vez_na_ordem_dos_textos() {
    let content = [
        ContentBlock::Text {
            text: "@b:x://2 @a:x://1".to_owned(),
        },
        ContentBlock::ToolResult {
            tool_use_id: "t".to_owned(),
            content: "@c:x://3".to_owned(),
            is_error: false,
        },
        ContentBlock::Text {
            text: "@a:x://1 e @a:x://4".to_owned(),
        },
    ];

    let found: Vec<String> = mentions(&content, &["a", "b", "c"])
        .into_iter()
        .map(|mention| format!("{}:{}", mention.server, mention.uri))
        .collect();

    assert_eq!(found, ["b:x://2", "a:x://1", "a:x://4"]);
}

#[test]
fn o_servidor_e_o_nome_conhecido_mais_longo_antes_do_uri() {
    let servers = ["plugin", "plugin:kit:extra"];

    assert_eq!(
        cited_of("@plugin:kit:extra:file:///a.md", &servers),
        [("plugin:kit:extra".to_owned(), "file:///a.md".to_owned())]
    );
    assert_eq!(
        cited_of("@plugin:file:///b.md @outro:file:///c.md", &servers),
        [("plugin".to_owned(), "file:///b.md".to_owned())]
    );
}

#[test]
fn o_link_de_um_arquivo_escapa_o_rotulo_e_codifica_o_destino() {
    let checkout = CheckoutId::new();
    assert_eq!(
        file_link(checkout, "docs/[v1] (rascunho) 100%.md"),
        format!(
            "[docs/\\[v1\\] (rascunho) 100%.md](worktree://{checkout}/docs/%5Bv1%5D%20%28rascunho%29%20100%25.md)"
        )
    );
}

#[test]
fn os_links_do_checkout_viram_resource_links_sem_repeticao() {
    let checkout = CheckoutId::new();
    let other = CheckoutId::new();
    let text = format!(
        "{} e {} de novo, {}, [x](worktree://{checkout}/../fora.md), \
         [y](worktree://{checkout}/a%ZZ) e {}",
        file_link(checkout, "docs/a b.md"),
        file_link(checkout, "docs/a b.md"),
        file_link(other, "outro.md"),
        file_link(checkout, "src/(x).rs"),
    );

    let links = resource_links(&text, checkout, Path::new("/projeto"));

    let names: Vec<&str> = links.iter().map(|link| link.name.as_str()).collect();
    assert_eq!(names, ["docs/a b.md", "src/(x).rs"]);
    assert_eq!(links[0].uri, "file:///projeto/docs/a%20b.md");
}

#[test]
fn o_texto_do_destino_volta_sem_os_codigos() {
    assert_eq!(decoded("a%20b%C3%A7").as_deref(), Some("a bç"));
    assert_eq!(decoded("a%2"), None);
    assert_eq!(decoded("a%FF"), None);
    assert_eq!(encoded("ç d"), "ç%20d");
}
