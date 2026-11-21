use super::substitute;

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn arguments_is_everything_as_typed_and_the_indexed_markers_count_from_zero() {
    let body = "Tudo: $ARGUMENTS. Primeiro: $0 ou $ARGUMENTS[0]. Segundo: $1 ou $ARGUMENTS[1].";

    let text = substitute(body, "\"hello world\" second", &[]);

    assert_eq!(
        text,
        "Tudo: \"hello world\" second. Primeiro: hello world ou hello world. Segundo: second ou \
         second."
    );
}

#[test]
fn the_names_of_arguments_take_the_positions_in_order_and_a_missing_one_is_empty() {
    let body = "Issue $issue na branch $branch, revisor [$reviewer].";

    let text = substitute(body, "42 main", &names(&["issue", "branch", "reviewer"]));

    assert_eq!(text, "Issue 42 na branch main, revisor [].");
}

#[test]
fn a_name_only_matches_as_a_whole_word_and_the_longest_name_wins() {
    let body = "$a/$ab/$abc/$a[0]/$a-b";

    let text = substitute(body, "um dois três", &names(&["a", "ab", "a-b"]));

    assert_eq!(text, "um/dois/$abc/$a[0]/três");
}

#[test]
fn an_indexed_marker_without_an_argument_stays_as_it_is() {
    let text = substitute("$0, $2 e $ARGUMENTS[5]", "só", &[]);

    assert_eq!(text, "só, $2 e $ARGUMENTS[5]");
}

#[test]
fn without_a_marker_that_receives_them_the_arguments_go_at_the_end() {
    assert_eq!(
        substitute("Revise o código.", "src/main.rs", &[]),
        "Revise o código.\n\nARGUMENTS: src/main.rs"
    );
    assert_eq!(
        substitute("Só o terceiro: $2.", "a b", &[]),
        "Só o terceiro: $2.\n\nARGUMENTS: a b"
    );
    assert_eq!(
        substitute("Com nome: [$alvo].", "", &names(&["alvo"])),
        "Com nome: []."
    );
    assert_eq!(
        substitute(
            "Nome sem argumento: [$alvo].",
            "x",
            &names(&["outro", "alvo"])
        ),
        "Nome sem argumento: []."
    );
}

#[test]
fn without_arguments_nothing_is_appended_and_arguments_is_empty() {
    assert_eq!(substitute("Faça: [$ARGUMENTS] $0", "", &[]), "Faça: [] $0");
    assert_eq!(substitute("Sem marcador.", "", &[]), "Sem marcador.");
}

#[test]
fn an_argument_that_looks_like_a_marker_goes_in_as_text() {
    let text = substitute("$0 / $1", "$1 $ARGUMENTS", &[]);

    assert_eq!(text, "$1 / $ARGUMENTS");
}

#[test]
fn a_backslash_before_a_marker_keeps_the_marker_as_text() {
    let text = substitute(
        "Custa \\$1.00, não $0; \\$ARGUMENTS e \\$nome ficam, \\$x e \\n também.",
        "x",
        &names(&["nome"]),
    );

    assert_eq!(
        text,
        "Custa $1.00, não x; $ARGUMENTS e $nome ficam, \\$x e \\n também."
    );
}

#[test]
fn a_dollar_that_starts_no_marker_stays_and_digits_glued_to_a_word_are_no_marker() {
    let text = substitute("R$ 10, $1a, $ e $_x: $0", "v", &[]);

    assert_eq!(text, "R$ 10, $1a, $ e $_x: v");
}

#[test]
fn quotes_and_backslashes_group_words_like_the_shell() {
    let text = substitute(
        "[$0] [$1] [$2] [$3]",
        r#"'um  dois' "três \"quatro\" \$x \n" cinco\ seis ''"#,
        &[],
    );

    assert_eq!(text, r#"[um  dois] [três "quatro" $x \n] [cinco seis] []"#);
}

#[test]
fn an_unclosed_quote_splits_the_arguments_only_at_the_spaces() {
    assert_eq!(
        substitute("[$0] [$1] [$2]", "a \"b c", &[]),
        "[a] [\"b] [c]"
    );
    assert_eq!(substitute("[$0] [$1]", "a 'b", &[]), "[a] ['b]");
    assert_eq!(substitute("[$0] [$1]", "a \"b\\", &[]), "[a] [\"b\\]");
}

#[test]
fn an_index_too_large_for_the_machine_stays_as_it_is() {
    let text = substitute(
        "$99999999999999999999999 $ARGUMENTS[99999999999999999999999]",
        "a",
        &[],
    );

    assert_eq!(
        text,
        "$99999999999999999999999 $ARGUMENTS[99999999999999999999999]\n\nARGUMENTS: a"
    );
}
