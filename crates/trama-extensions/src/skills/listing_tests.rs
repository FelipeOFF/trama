use std::collections::HashMap;
use std::path::PathBuf;

use super::*;
use crate::skills::SkillSource;

fn skill(name: &str, description: &str) -> Skill {
    Skill {
        name: name.to_owned(),
        description: description.to_owned(),
        when_to_use: None,
        argument_hint: None,
        arguments: Vec::new(),
        user_invocable: true,
        model_invocable: true,
        hooks: None,
        action: None,
        body: String::new(),
        file: PathBuf::from(format!("/skills/{name}/SKILL.md")),
        source: SkillSource::Personal,
    }
}

fn entry_text(name: &str, description: Option<&str>, source: &str) -> String {
    let description = description
        .map(|text| format!("<description>{text}</description>\n"))
        .unwrap_or_default();
    format!("<skill>\n<name>{name}</name>\n{description}<source>{source}</source>\n</skill>\n")
}

fn block(entries: &[String]) -> String {
    format!(
        "<available_skills>\n{}</available_skills>",
        entries.concat()
    )
}

#[test]
fn a_listagem_tem_o_nome_a_descricao_e_a_origem_de_cada_skill_do_modelo() {
    let mut project = skill("doc", "Escreve <docs> & notas");
    project.source = SkillSource::Project;
    let mut hidden = skill("deploy", "Só a pessoa invoca");
    hidden.model_invocable = false;
    let skills = [hidden, project, skill("pdf", "Lê PDFs")];

    let listed = listing(&skills, usize::MAX, &HashMap::new());

    assert_eq!(
        listed.as_deref(),
        Some(
            block(&[
                entry_text("doc", Some("Escreve &lt;docs&gt; &amp; notas"), "project"),
                entry_text("pdf", Some("Lê PDFs"), "personal"),
            ])
            .as_str()
        )
    );
}

#[test]
fn sem_skill_que_o_modelo_invoque_nao_ha_listagem() {
    let mut hidden = skill("deploy", "Só a pessoa invoca");
    hidden.model_invocable = false;

    assert_eq!(listing(&[], usize::MAX, &HashMap::new()), None);
    assert_eq!(listing(&[hidden], usize::MAX, &HashMap::new()), None);
}

#[test]
fn acima_do_orcamento_saem_as_descricoes_das_menos_invocadas_e_ficam_os_nomes() {
    let skills = [
        skill("a", "Primeira"),
        skill("b", "Segunda"),
        skill("c", "Terceira"),
    ];
    let invocations = HashMap::from([("a".to_owned(), 5), ("b".to_owned(), 1)]);
    let full = block(&[
        entry_text("a", Some("Primeira"), "personal"),
        entry_text("b", Some("Segunda"), "personal"),
        entry_text("c", Some("Terceira"), "personal"),
    ]);
    let without_c = block(&[
        entry_text("a", Some("Primeira"), "personal"),
        entry_text("b", Some("Segunda"), "personal"),
        entry_text("c", None, "personal"),
    ]);
    let only_a = block(&[
        entry_text("a", Some("Primeira"), "personal"),
        entry_text("b", None, "personal"),
        entry_text("c", None, "personal"),
    ]);
    let bare = block(&[
        entry_text("a", None, "personal"),
        entry_text("b", None, "personal"),
        entry_text("c", None, "personal"),
    ]);

    let at = |budget: usize| listing(&skills, budget, &invocations).unwrap();

    assert_eq!(at(full.chars().count()), full);
    assert_eq!(at(full.chars().count() - 1), without_c);
    assert_eq!(at(without_c.chars().count()), without_c);
    assert_eq!(at(without_c.chars().count() - 1), only_a);
    assert_eq!(at(only_a.chars().count() - 1), bare);
    assert_eq!(at(0), bare);
}

#[test]
fn no_empate_das_invocacoes_a_descricao_sai_pela_ordem_do_nome() {
    let skills = [skill("a", "Primeira"), skill("b", "Segunda")];
    let full = block(&[
        entry_text("a", Some("Primeira"), "personal"),
        entry_text("b", Some("Segunda"), "personal"),
    ]);

    let listed = listing(&skills, full.chars().count() - 1, &HashMap::new()).unwrap();

    assert_eq!(
        listed,
        block(&[
            entry_text("a", None, "personal"),
            entry_text("b", Some("Segunda"), "personal"),
        ])
    );
}

#[test]
fn a_descricao_leva_o_when_to_use_numa_linha_e_tem_um_teto() {
    let mut joined = skill("pdf", "Lê PDFs\n  e   imagens.");
    joined.when_to_use = Some("Quando a pessoa\nmanda um PDF.".to_owned());
    let long = skill("longa", &"é".repeat(MAX_DESCRIPTION_CHARS + 10));

    assert_eq!(
        summary(&joined),
        "Lê PDFs e imagens. Quando a pessoa manda um PDF."
    );
    let cut = summary(&long);
    assert_eq!(cut.chars().count(), MAX_DESCRIPTION_CHARS);
    assert!(cut.ends_with("é…"), "{cut}");
    let exact = skill("exata", &"a".repeat(MAX_DESCRIPTION_CHARS));
    assert_eq!(summary(&exact), "a".repeat(MAX_DESCRIPTION_CHARS));
}
