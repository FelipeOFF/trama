// Testes ficam fora da cobertura; falhas de asserção encerram o teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde_json::json;

use super::*;

#[test]
fn numbers_are_written_as_javascript_writes_them() {
    let cases = [
        (0.0, "0"),
        (-0.0, "0"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
        (100.0, "100"),
        (0.1, "0.1"),
        (-2.5, "-2.5"),
        (123.456, "123.456"),
        (0.000_001, "0.000001"),
        (1e-7, "1e-7"),
        (1.5e-7, "1.5e-7"),
        (1e21, "1e+21"),
        (123_456_789_012_345_680_000.0, "123456789012345680000"),
        (9_007_199_254_740_994.0, "9007199254740994"),
        (5e-324, "5e-324"),
        (f64::MAX, "1.7976931348623157e+308"),
    ];
    for (value, text) in cases {
        assert_eq!(number(value), text, "{value:?}");
    }
}

#[test]
fn stringify_keeps_key_order_and_javascript_escapes() {
    let value =
        json!({"b": [1, 1.5, 1e21, null, true], "a": "q\"\\\u{1}\u{8}\u{c}\r\t\n\u{2028}😀"});
    assert_eq!(
        stringify(&value),
        "{\"b\":[1,1.5,1e+21,null,true],\"a\":\"q\\\"\\\\\\u0001\\b\\f\\r\\t\\n\u{2028}😀\"}"
    );
}

#[test]
fn slices_count_utf16_units_and_mark_a_split_pair() {
    assert_eq!(len("a😀b"), 4);
    assert_eq!(head("a😀b", 2.0), "a\u{FFFD}");
    assert_eq!(head("a😀b", 3.0), "a😀");
    assert_eq!(head("a😀b", f64::NAN), "");
    assert_eq!(head("a😀b", -1.0), "a😀");
    assert_eq!(tail("a😀b", 2), "\u{FFFD}b");
    assert_eq!(tail("ab", 5), "ab");
}

#[test]
fn whitespace_is_the_javascript_set() {
    assert!(is_blank("\u{FEFF}\u{A0}\u{3000} \t"));
    assert!(!is_blank("\u{85}"));
    assert!(!is_blank("\u{180E}"));
    assert_eq!(collapse_spaces("a \n\t b\u{A0}c"), "a b c");
}

#[test]
fn array_indexes_are_non_negative_integers() {
    assert_eq!(array_index(-0.0), Some(0));
    assert_eq!(array_index(3.0), Some(3));
    assert_eq!(array_index(0.5), None);
    assert_eq!(array_index(-1.0), None);
    assert_eq!(array_index(f64::NAN), None);
    assert_eq!(array_index(f64::INFINITY), None);
}
