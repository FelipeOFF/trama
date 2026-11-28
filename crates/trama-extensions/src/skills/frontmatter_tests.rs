use serde_json::json;

use super::*;

#[test]
fn o_frontmatter_entre_as_linhas_de_tracos_da_os_campos_e_o_resto_e_o_corpo() {
    let parsed =
        parse("---\nname: pdf\ndescription: Lê PDFs\n---\n\n# PDF\n\nUse o pdftotext.\n\n");

    assert_eq!(parsed.fields.name.as_deref(), Some("pdf"));
    assert_eq!(parsed.fields.description.as_deref(), Some("Lê PDFs"));
    assert_eq!(parsed.body, "# PDF\n\nUse o pdftotext.");
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
}

#[test]
fn sem_frontmatter_o_arquivo_inteiro_e_o_corpo() {
    let parsed = parse("\n\n# Notas\n  recuado\n");

    assert_eq!(parsed.fields, Fields::default());
    assert_eq!(parsed.body, "# Notas\n  recuado");
    assert!(parsed.problems.is_empty());
}

#[test]
fn as_quebras_de_linha_do_windows_e_o_bom_valem() {
    let parsed = parse("\u{feff}---\r\nname: pdf\r\n---\r\ncorpo\r\n");

    assert_eq!(parsed.fields.name.as_deref(), Some("pdf"));
    assert_eq!(parsed.body, "corpo");
}

#[test]
fn um_frontmatter_vazio_nao_tem_campos_nem_problema() {
    let parsed = parse("---\n---\ncorpo");

    assert_eq!(parsed.fields, Fields::default());
    assert_eq!(parsed.body, "corpo");
    assert!(parsed.problems.is_empty());
}

#[test]
fn sem_a_linha_que_fecha_o_frontmatter_a_skill_fica_sem_campos() {
    let parsed = parse("---\nname: pdf\ncorpo\n");

    assert_eq!(parsed.fields, Fields::default());
    assert_eq!(parsed.body, "name: pdf\ncorpo");
    assert_eq!(parsed.problems.len(), 1);
    assert!(
        parsed.problems[0].contains("`---`"),
        "{:?}",
        parsed.problems
    );
}

#[test]
fn um_yaml_invalido_deixa_a_skill_sem_campos_com_o_erro() {
    let parsed = parse("---\nname: pdf\nargument-hint: [arquivo] [página]\n---\ncorpo");

    assert_eq!(parsed.fields, Fields::default());
    assert_eq!(parsed.body, "corpo");
    assert_eq!(parsed.problems.len(), 1);
    assert!(
        parsed.problems[0].starts_with("o frontmatter não é um YAML válido"),
        "{:?}",
        parsed.problems
    );
}

#[test]
fn um_yaml_que_nao_e_um_mapa_deixa_a_skill_sem_campos() {
    let parsed = parse("---\n- name\n- pdf\n---\ncorpo");

    assert_eq!(parsed.fields, Fields::default());
    assert_eq!(parsed.problems.len(), 1);
    assert!(parsed.problems[0].contains("mapa"), "{:?}", parsed.problems);
}

#[test]
fn todos_os_campos_que_o_trama_usa_sao_lidos() {
    let parsed = parse(
        "---\n\
         name: revisa\n\
         description: Revisa o diff\n\
         when_to_use: Quando a pessoa pede revisão\n\
         user-invocable: false\n\
         disable-model-invocation: true\n\
         arguments: [base, alvo]\n\
         argument-hint: \"<base> <alvo>\"\n\
         hooks:\n  PreToolUse:\n    - matcher: Bash\n      hooks:\n        - type: command\n          \
         command: ./checa.sh\n          once: true\n\
         ---\ncorpo",
    );

    assert_eq!(
        parsed.fields,
        Fields {
            name: Some("revisa".to_owned()),
            description: Some("Revisa o diff".to_owned()),
            when_to_use: Some("Quando a pessoa pede revisão".to_owned()),
            user_invocable: Some(false),
            disable_model_invocation: Some(true),
            arguments: vec!["base".to_owned(), "alvo".to_owned()],
            argument_hint: Some("<base> <alvo>".to_owned()),
            hooks: Some(json!({
                "PreToolUse": [{
                    "matcher": "Bash",
                    "hooks": [{ "type": "command", "command": "./checa.sh", "once": true }]
                }]
            })),
            action: None,
        }
    );
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
}

#[test]
fn os_campos_que_o_trama_ignora_nao_sao_problema() {
    let parsed = parse(
        "---\nname: pdf\nallowed-tools: Bash(git *)\nmodel: opus\ncontext: fork\nmetadata:\n  \
         versao: 2\n---\ncorpo",
    );

    assert_eq!(parsed.fields.name.as_deref(), Some("pdf"));
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
}

#[test]
fn os_argumentos_tambem_valem_num_texto_separado_por_espacos() {
    let parsed = parse("---\narguments: base  alvo\n---\n");

    assert_eq!(parsed.fields.arguments, ["base", "alvo"]);
}

#[test]
fn a_dica_de_argumentos_entre_colchetes_vira_texto_de_novo() {
    let parsed = parse("---\nargument-hint: [arquivo, 2]\n---\n");

    assert_eq!(parsed.fields.argument_hint.as_deref(), Some("[arquivo, 2]"));
}

#[test]
fn um_texto_vazio_conta_como_campo_ausente() {
    let parsed = parse("---\nname: \"  \"\ndescription:\n---\ncorpo");

    assert_eq!(parsed.fields.name, None);
    assert_eq!(parsed.fields.description, None);
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
}

#[test]
fn um_campo_conhecido_com_o_tipo_errado_e_ignorado_com_um_problema() {
    let parsed = parse(
        "---\n\
         name: [pdf]\n\
         description: 3\n\
         when_to_use: {a: 1}\n\
         user-invocable: talvez\n\
         disable-model-invocation: 1\n\
         arguments: [base, 2]\n\
         argument-hint: {a: 1}\n\
         hooks: [PreToolUse]\n\
         ---\ncorpo",
    );

    assert_eq!(parsed.fields, Fields::default());
    let fields: Vec<&str> = parsed
        .problems
        .iter()
        .map(|problem| problem.split('`').nth(1).unwrap_or_default())
        .collect();
    assert_eq!(
        fields,
        [
            "name",
            "description",
            "when_to_use",
            "user-invocable",
            "disable-model-invocation",
            "arguments",
            "argument-hint",
            "hooks"
        ]
    );
}

#[test]
fn the_trama_action_metadata_marks_a_land_skill() {
    let parsed =
        parse("---\nname: ship\nmetadata:\n  trama-action: land\n  owner: me\n---\nShip it.");

    assert_eq!(parsed.fields.action, Some(SkillAction::Land));
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
}

#[test]
fn metadata_without_an_action_marks_nothing() {
    let parsed = parse("---\nmetadata:\n  owner: me\n---\ncorpo");

    assert_eq!(parsed.fields.action, None);
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
}

#[test]
fn an_unknown_action_or_metadata_that_is_not_a_map_is_ignored_with_a_problem() {
    let unknown = parse("---\nmetadata:\n  trama-action: deploy\n---\ncorpo");
    let not_a_map = parse("---\nmetadata: land\n---\ncorpo");

    assert_eq!(unknown.fields.action, None);
    assert_eq!(unknown.problems.len(), 1);
    assert!(
        unknown.problems[0].contains("deploy"),
        "{:?}",
        unknown.problems
    );
    assert_eq!(not_a_map.fields.action, None);
    assert_eq!(not_a_map.problems.len(), 1);
    assert!(
        not_a_map.problems[0].contains("`metadata`"),
        "{:?}",
        not_a_map.problems
    );
}
