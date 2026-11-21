use std::sync::Arc;

use serde_json::{Value, json};

use super::*;

fn tool(id: &str, description: &str, schema: &Value) -> McpTool {
    let Value::Object(schema) = schema.clone() else {
        panic!("o schema precisa ser um objeto")
    };
    let name = id.split_once("__").map_or(id, |(_, name)| name);
    McpTool::new(
        id.to_owned(),
        name.to_owned(),
        description.to_owned(),
        Arc::new(schema),
    )
}

fn found<'a>(server: &'a str, tool: &'a McpTool, exact: bool) -> Match<'a> {
    Match {
        server: Some(server),
        tool,
        score: 0,
        exact,
    }
}

fn schema() -> Value {
    json!({
        "properties": {"a": {"type": "string"}, "b": {"type": "number"}},
        "required": ["a"],
        "type": "object",
    })
}

#[test]
fn os_dois_primeiros_tem_schema_ate_o_decimo_os_parametros_e_depois_so_a_descricao() {
    let tools: Vec<McpTool> = (0..21)
        .map(|n| tool(&format!("s__t{n:02}"), "Faz algo.", &schema()))
        .collect();
    let matches: Vec<Match<'_>> = tools.iter().map(|tool| found("s", tool, false)).collect();

    let listed = listing(&matches, "");

    assert_eq!(listed.matches("## Server `s`").count(), 1, "{listed}");
    assert_eq!(listed.matches("```json\n").count(), 2, "{listed}");
    assert_eq!(
        listed
            .matches(
                "Parameters: `a`*, `b` (`*` = required). Search its exact ID for the full schema \
                 before calling it."
            )
            .count(),
        8,
        "{listed}"
    );
    assert_eq!(
        listed
            .matches("Schema omitted: search its exact ID for the full schema before calling it.")
            .count(),
        10,
        "{listed}"
    );
    assert!(!listed.contains("`s__t20`"), "{listed}");
    assert!(
        listed.contains("\n\nShowing 20 of 21 matching tools. Only the tools shown"),
        "{listed}"
    );
}

#[test]
fn cada_troca_de_servidor_abre_uma_secao() {
    let (a, b, c) = (
        tool("a__um", "Um.", &schema()),
        tool("b__dois", "Dois.", &schema()),
        tool("a__tres", "Três.", &schema()),
    );
    let matches = [
        found("a", &a, false),
        found("b", &b, false),
        found("a", &c, false),
    ];

    let listed = listing(&matches, "");

    let headings: Vec<&str> = listed
        .lines()
        .filter(|line| line.starts_with("## "))
        .collect();
    assert_eq!(
        headings,
        ["## Server `a`", "## Server `b`", "## Server `a`"]
    );
}

#[test]
fn um_schema_grande_demais_cai_para_os_parametros_salvo_no_id_exato() {
    let properties: serde_json::Map<String, Value> = (0..700)
        .map(|n| (format!("campo_{n:03}"), json!({"type": "string"})))
        .collect();
    let big = json!({"type": "object", "properties": properties});
    let huge = tool("s__grande", "Grande.", &big);

    let ranked = listing(&[found("s", &huge, false)], "grande");
    let exact = listing(&[found("s", &huge, true)], "s__grande");

    assert!(!ranked.contains("```json"), "{ranked}");
    assert!(ranked.contains("Parameters: `campo_000`, "), "{ranked}");
    assert!(exact.contains("```json\n{"), "{exact}");
}

#[test]
fn as_entradas_param_quando_nem_a_forma_minima_cabe_no_orcamento() {
    let properties: serde_json::Map<String, Value> = (0..2000)
        .map(|n| (format!("campo_{n:04}"), json!({"type": "string"})))
        .collect();
    let big = json!({"type": "object", "properties": properties});
    let first = tool("s__primeira", "Primeira.", &big);
    let second = tool("s__segunda", "Segunda.", &schema());

    let listed = listing(
        &[found("s", &first, true), found("s", &second, false)],
        "s__primeira",
    );

    assert!(listed.contains("### `s__primeira`"), "{listed}");
    assert!(!listed.contains("### `s__segunda`"), "{listed}");
    assert!(
        listed.contains("Showing 1 of 2 matching tools."),
        "{listed}"
    );
}

#[test]
fn a_forma_compacta_passa_para_a_minima_quando_os_parametros_estouram_o_orcamento() {
    let properties: serde_json::Map<String, Value> = (0..400)
        .map(|n| (format!("parametro_{n:03}"), json!({"type": "string"})))
        .collect();
    let wide = json!({"type": "object", "properties": properties});
    let tools: Vec<McpTool> = (0..10)
        .map(|n| tool(&format!("s__t{n}"), "Larga.", &wide))
        .collect();
    let matches: Vec<Match<'_>> = tools.iter().map(|tool| found("s", tool, false)).collect();

    let listed = listing(&matches, "");

    assert!(listed.contains("Parameters: `parametro_000`"), "{listed}");
    assert!(listed.contains("Schema omitted"), "{listed}");
}

#[test]
fn sem_parametros_a_forma_compacta_diz_que_nao_ha() {
    let plain = tool("s__simples", "Simples.", &json!({"type": "object"}));

    assert!(compact(&plain).contains("Parameters: none. Search its exact ID"));
}

#[test]
fn a_descricao_vazia_avisa_e_a_longa_e_cortada() {
    let empty = tool("s__vazia", "  ", &schema());
    let long = tool("s__longa", &"é".repeat(SHORT_DESCRIPTION), &schema());

    assert_eq!(description(&empty, SHORT_DESCRIPTION), "(no description)");
    let cut = description(&long, SHORT_DESCRIPTION);
    assert!(cut.ends_with('…'), "{cut}");
    assert_eq!(cut.len(), SHORT_DESCRIPTION + '…'.len_utf8());
}

#[test]
fn o_nome_pesa_mais_que_o_servidor_e_ele_mais_que_a_descricao() {
    let issues = tool("github__list_issues", "Lists the tickets.", &schema());
    let words = |query: &str| -> Vec<String> { query.split(' ').map(str::to_owned).collect() };

    assert_eq!(score("github", &issues, &words("issues")), Some(3));
    assert_eq!(score("github", &issues, &words("github")), Some(2));
    assert_eq!(score("github", &issues, &words("tickets")), Some(1));
    // `list` casa com o nome e com o `Lists` da descrição; `tickets`, só com a descrição.
    assert_eq!(score("github", &issues, &words("list tickets")), Some(5));
    assert_eq!(score("github", &issues, &words("gitlab")), None);
    assert_eq!(score("github", &issues, &[]), Some(0));
}

#[test]
fn os_nomes_param_em_dez_e_contam_o_resto() {
    let names: Vec<String> = (1..=12).map(|n| format!("s{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();

    assert_eq!(
        named(&names),
        "`s1`, `s2`, `s3`, `s4`, `s5`, `s6`, `s7`, `s8`, `s9`, `s10` and 2 more"
    );
    assert_eq!(named(&names[..2]), "`s1`, `s2`");
}

#[test]
fn sem_nada_que_case_a_busca_diz_a_consulta() {
    assert_eq!(listing(&[], " issues "), "No MCP tool matches `issues`.");
}
