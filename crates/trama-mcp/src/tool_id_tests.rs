use super::*;

#[test]
fn o_id_junta_o_servidor_e_a_tool_por_dois_sublinhados() {
    assert_eq!(
        tool_id("github", "list_issues").as_deref(),
        Some("github__list_issues")
    );
}

#[test]
fn caracteres_fora_do_conjunto_viram_um_sublinhado_so() {
    assert_eq!(
        tool_id("meu servidor", "a.b/c").as_deref(),
        Some("meu_servidor__a_b_c")
    );
    assert_eq!(tool_id("x", "a__b").as_deref(), Some("x__a_b"));
    assert_eq!(tool_id("x-y", "z").as_deref(), Some("x-y__z"));
}

#[test]
fn uma_parte_sem_letra_nem_numero_nao_tem_id() {
    assert_eq!(tool_id("___", "tool"), None);
    assert_eq!(tool_id("server", "--"), None);
    assert_eq!(tool_id("server", ""), None);
}
