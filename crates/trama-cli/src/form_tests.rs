// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde_json::{Value, json};

use super::{Field, choice, fields};

fn field(property: &Value, required: bool) -> Field {
    let schema = json!({
        "type": "object",
        "properties": {"campo": property},
        "required": if required { json!(["campo"]) } else { json!([]) },
    });
    fields(&schema).remove(0)
}

#[test]
fn a_choice_is_a_number_from_one_to_the_count() {
    assert_eq!(choice("2", 3), Ok(1));
    assert_eq!(choice("0", 3), Err("escolha um número de 1 a 3".to_owned()));
    assert_eq!(choice("x", 3), Err("escolha um número de 1 a 3".to_owned()));
}

#[test]
fn a_schema_without_properties_has_no_fields() {
    assert_eq!(fields(&json!({"type": "object"})), []);
}

#[test]
fn text_respects_the_length_limits() {
    let text = field(
        &json!({"type": "string", "minLength": 2, "maxLength": 3}),
        true,
    );

    assert_eq!(text.label(), "campo");
    assert_eq!(text.header(), Vec::<String>::new());
    assert_eq!(
        text.parse("a"),
        Err("escreva pelo menos 2 caracteres".to_owned())
    );
    assert_eq!(
        text.parse("abcd"),
        Err("escreva no máximo 3 caracteres".to_owned())
    );
    assert_eq!(text.parse("abc"), Ok(Some(json!("abc"))));
    assert_eq!(text.parse(""), Err("o campo é obrigatório".to_owned()));
}

#[test]
fn numbers_take_a_decimal_comma_and_respect_the_limits() {
    let number = field(
        &json!({"type": "number", "minimum": 1, "maximum": 2.5}),
        false,
    );

    assert_eq!(number.label(), "campo (número, opcional)");
    assert_eq!(number.parse("1,5"), Ok(Some(json!(1.5))));
    assert_eq!(
        number.parse("0.5"),
        Err("responda com 1 ou mais".to_owned())
    );
    assert_eq!(
        number.parse("3"),
        Err("responda com 2.5 ou menos".to_owned())
    );
    assert_eq!(number.parse("um"), Err("responda com um número".to_owned()));
    assert_eq!(number.parse(""), Ok(None));
}

#[test]
fn an_integer_refuses_fractions_and_uses_its_default_when_empty() {
    let integer = field(&json!({"type": "integer", "default": 3}), true);

    assert_eq!(integer.label(), "campo (número inteiro) [3]");
    assert_eq!(
        integer.parse("1.5"),
        Err("responda com um número inteiro".to_owned())
    );
    assert_eq!(integer.parse(""), Ok(Some(json!(3))));
}

#[test]
fn a_boolean_takes_yes_and_no_in_portuguese_and_english() {
    let boolean = field(&json!({"type": "boolean", "default": false}), false);

    assert_eq!(boolean.label(), "campo (s/n, opcional) [n]");
    assert_eq!(boolean.parse("Sim"), Ok(Some(json!(true))));
    assert_eq!(boolean.parse("no"), Ok(Some(json!(false))));
    assert_eq!(boolean.parse("talvez"), Err("responda s ou n".to_owned()));
}

#[test]
fn an_untitled_enum_lists_its_values_and_takes_the_number() {
    let choice = field(
        &json!({"type": "string", "title": "Cor", "description": "A cor", "enum": ["azul", "verde"]}),
        true,
    );

    assert_eq!(choice.header(), ["A cor", "  1. azul", "  2. verde"]);
    assert_eq!(choice.label(), "Cor (1-2)");
    assert_eq!(choice.parse("2"), Ok(Some(json!("verde"))));
    assert_eq!(
        choice.parse("3"),
        Err("escolha um número de 1 a 2".to_owned())
    );
}

#[test]
fn a_multiple_choice_takes_numbers_separated_by_commas_within_the_limits() {
    let choices = field(
        &json!({
            "type": "array", "minItems": 1, "maxItems": 2, "default": ["a"],
            "items": {"anyOf": [
                {"const": "a", "title": "A"}, {"const": "b", "title": "B"}, {"const": "c"},
            ]},
        }),
        true,
    );

    assert_eq!(choices.header(), ["  1. A", "  2. B", "  3. c"]);
    assert_eq!(choices.label(), "campo (números separados por vírgula) [a]");
    assert_eq!(choices.parse("1, 3"), Ok(Some(json!(["a", "c"]))));
    assert_eq!(
        choices.parse("1,2,3"),
        Err("escolha no máximo 2".to_owned())
    );
    assert_eq!(
        choices.parse("4"),
        Err("escolha um número de 1 a 3".to_owned())
    );
    assert_eq!(choices.parse(""), Ok(Some(json!(["a"]))));
}

#[test]
fn a_multiple_choice_can_require_a_minimum() {
    let choices = field(
        &json!({"type": "array", "minItems": 2, "items": {"type": "string", "enum": ["a", "b"]}}),
        true,
    );

    assert_eq!(choices.parse("1"), Err("escolha pelo menos 2".to_owned()));
}

#[test]
fn an_unknown_type_is_asked_as_text_and_a_number_default_shows_as_is() {
    let other = field(&json!({"type": "date", "default": 1.5}), false);

    assert_eq!(other.label(), "campo (opcional) [1.5]");
    assert_eq!(other.parse("amanhã"), Ok(Some(json!("amanhã"))));
}

#[test]
fn text_with_a_format_of_the_elicitation_schema_asks_again_until_it_fits() {
    let cases = [
        (
            "email",
            "campo (e-mail)",
            &["ana@exemplo.com", "ana.souza+mcp@sub.exemplo.com.br"][..],
            &[
                "ana",
                "ana@",
                "@exemplo.com",
                "ana@exemplo",
                "ana souza@exemplo.com",
            ][..],
            "escreva um e-mail, como nome@exemplo.com",
        ),
        (
            "uri",
            "campo (URI)",
            &["https://exemplo.com/caminho?x=1", "mailto:ana@exemplo.com"][..],
            &[
                "exemplo.com",
                "1http://x",
                "https://exemplo .com",
                "https:",
                "://x",
            ][..],
            "escreva um URI com o esquema, como https://exemplo.com",
        ),
        (
            "date",
            "campo (AAAA-MM-DD)",
            &["2026-11-21", "2024-02-29"][..],
            &[
                "21/11/2026",
                "2026-13-01",
                "2025-02-29",
                "20261121",
                "2026-11-21T10:00:00Z",
            ][..],
            "escreva uma data no formato AAAA-MM-DD, como 2026-11-21",
        ),
        (
            "date-time",
            "campo (AAAA-MM-DDTHH:MM:SS com o fuso)",
            &["2026-11-21T14:30:00-03:00", "2026-11-21T17:30:00.5Z"][..],
            &[
                "2026-11-21",
                "2026-11-21T14:30:00",
                "2026-11-21T25:00:00Z",
                "amanhã",
            ][..],
            "escreva uma data e hora no formato AAAA-MM-DDTHH:MM:SS com o fuso, como \
             2026-11-21T14:30:00-03:00",
        ),
    ];
    for (format, label, fit, misfit, error) in cases {
        let text = field(&json!({"type": "string", "format": format}), true);

        assert_eq!(text.label(), label, "{format}");
        for &answer in fit {
            assert_eq!(
                text.parse(answer),
                Ok(Some(json!(answer))),
                "{format}: {answer}"
            );
        }
        for &answer in misfit {
            assert_eq!(
                text.parse(answer),
                Err(error.to_owned()),
                "{format}: {answer}"
            );
        }
    }
}

#[test]
fn an_unknown_format_takes_any_text() {
    let text = field(&json!({"type": "string", "format": "hostname"}), true);

    assert_eq!(text.label(), "campo");
    assert_eq!(
        text.parse("qualquer coisa"),
        Ok(Some(json!("qualquer coisa")))
    );
}
