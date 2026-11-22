#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{Assignment, Invalid, check_name, parse, readable};

fn assignment(name: &str, value: &str) -> Assignment {
    Assignment {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn each_line_assigns_a_value_with_quotes_escapes_exports_and_comments() {
    let text = "\u{feff}# comentário\n\
                PLAIN = valor com espaço  # comentário\n\
                export EXPORTED=exportado\n\
                SINGLE='literal \\n #sem comentário'\n\
                DOUBLE=\"linha\\num\\t\\\"aspas\\\" \\\\ \\x\"\n\
                MULTI=\"primeira\nsegunda\"\n\
                EMPTY=\n\
                HASH=sem#comentario\n";

    assert_eq!(
        parse(text).unwrap(),
        [
            assignment("PLAIN", "valor com espaço"),
            assignment("EXPORTED", "exportado"),
            assignment("SINGLE", "literal \\n #sem comentário"),
            assignment("DOUBLE", "linha\num\t\"aspas\" \\ \\x"),
            assignment("MULTI", "primeira\nsegunda"),
            assignment("EMPTY", ""),
            assignment("HASH", "sem#comentario"),
        ]
    );
}

#[test]
fn a_line_that_does_not_parse_refuses_the_file_with_its_number() {
    let cases = [
        ("OK=1\nSEM_IGUAL\n", 2, "falta o `=` de `NOME=valor`"),
        (
            "OK=1\n\n1NOME=valor\n",
            3,
            "o nome `1NOME` não vale para um segredo: use letras, dígitos e `_`, começando por \
             letra ou `_`",
        ),
        ("ABERTA=\"sem fechar\n", 1, "a aspa \" aberta não fecha"),
        (
            "SOBRA='valor' resto\n",
            1,
            "sobra texto depois da aspa que fecha o valor",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse(text).unwrap_err(),
            Invalid {
                line,
                message: message.to_owned(),
            },
            "{text:?}"
        );
    }
}

#[test]
fn the_readable_assignments_skip_the_lines_that_do_not_parse() {
    let text = "PRIMEIRO=um\nquebrada\n9X=nome-ruim\nSEGUNDO='dois'\nSOBRA='x' y\nTERCEIRO=três";

    assert_eq!(
        readable(text),
        [
            ("PRIMEIRO".to_owned(), "um".to_owned()),
            ("SEGUNDO".to_owned(), "dois".to_owned()),
            ("TERCEIRO".to_owned(), "três".to_owned()),
        ]
    );
}

#[test]
fn a_name_has_ascii_letters_digits_and_underscores_starting_with_a_letter_or_underscore() {
    for valid in ["A", "_X", "api_TOKEN_2"] {
        assert!(check_name(valid).is_ok(), "{valid}");
    }
    for invalid in ["", "2A", "A-B", "AÇÃO", "A B"] {
        assert!(check_name(invalid).is_err(), "{invalid}");
    }
}
