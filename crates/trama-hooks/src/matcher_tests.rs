// Asserções devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

fn standard(pattern: &str) -> Matcher {
    Matcher::parse(Some(pattern), Syntax::Standard).unwrap()
}

#[test]
fn sem_texto_asterisco_ou_vazio_casam_tudo() {
    for matcher in [
        Matcher::parse(None, Syntax::Standard).unwrap(),
        standard("*"),
        standard(""),
        standard("   "),
    ] {
        assert!(matcher.matches("Bash"));
        assert!(matcher.matches(""));
    }
}

#[test]
fn um_nome_casa_so_ele_inteiro_com_maiusculas_como_estao() {
    let matcher = standard("Bash");

    assert!(matcher.matches("Bash"));
    assert!(!matcher.matches("bash"));
    assert!(!matcher.matches("BashOutput"));
}

#[test]
fn uma_lista_aceita_barra_e_virgula_com_espacos() {
    for pattern in ["Edit|Write", "Edit, Write", "Edit ,Write"] {
        let matcher = standard(pattern);

        assert!(matcher.matches("Edit"), "{pattern}");
        assert!(matcher.matches("Write"), "{pattern}");
        assert!(!matcher.matches("Read"), "{pattern}");
    }
}

#[test]
fn outro_caractere_vira_regex_sem_ancora() {
    let matcher = standard("Edit.*");

    assert!(matcher.matches("Edit"));
    assert!(matcher.matches("NotebookEdit"));
    assert!(!standard("^Edit$").matches("NotebookEdit"));
}

#[test]
fn as_tools_mcp_casam_pelo_prefixo_so_com_regex() {
    assert!(standard("mcp__memory__.*").matches("mcp__memory__create"));
    assert!(!standard("mcp__memory").matches("mcp__memory__create"));
}

#[test]
fn na_sintaxe_estreita_hifen_espaco_e_virgula_levam_a_regex() {
    let exact = Matcher::parse(Some("rate_limit|overloaded"), Syntax::Narrow).unwrap();
    assert!(exact.matches("rate_limit"));
    assert!(!exact.matches("xrate_limit"));

    let pattern = Matcher::parse(Some("a-b"), Syntax::Narrow).unwrap();
    assert!(pattern.matches("xa-bx"));
    assert!(!standard("a-b").matches("xa-bx"));
}

#[test]
fn regex_invalida_e_recusada_com_o_texto() {
    let error = Matcher::parse(Some("Edit("), Syntax::Standard).unwrap_err();

    assert_eq!(error.pattern, "Edit(");
    assert!(!error.reason.is_empty());
    assert!(error.to_string().contains("Edit("));
}
