use super::*;

#[test]
fn texto_sem_crases_ganha_tres() {
    assert_eq!(fenced("ok"), "```\nok\n```");
}

#[test]
fn o_cercado_tem_uma_crase_a_mais_que_a_maior_sequencia() {
    assert_eq!(fenced("a ``` b"), "````\na ``` b\n````");
    assert_eq!(fenced("`x` e `````"), "``````\n`x` e `````\n``````");
}

#[test]
fn sequencias_curtas_nao_aumentam_o_minimo() {
    assert_eq!(fenced("`a` ``b``"), "```\n`a` ``b``\n```");
}

#[test]
fn a_quebra_final_do_texto_nao_duplica() {
    assert_eq!(fenced("linha\n"), "```\nlinha\n```");
}

#[test]
fn texto_vazio_vira_bloco_vazio() {
    assert_eq!(fenced(""), "```\n```");
}

#[test]
fn a_linguagem_vem_depois_das_crases_que_abrem() {
    assert_eq!(fenced_as("json", "{}"), "```json\n{}\n```");
}
