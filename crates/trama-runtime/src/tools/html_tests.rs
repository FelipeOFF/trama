// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

fn open(name: &str, attributes: &[(&str, &str)]) -> Token<'static> {
    Token::Open {
        name: name.to_owned(),
        attributes: attributes
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    }
}

fn close(name: &str) -> Token<'static> {
    Token::Close {
        name: name.to_owned(),
    }
}

fn text(text: &str) -> Token<'static> {
    Token::Text(Cow::Owned(text.to_owned()))
}

fn tokens(html: &str) -> Vec<Token<'_>> {
    Tokens::new(html).collect()
}

#[test]
fn tags_and_text_come_in_order_with_names_in_lowercase() {
    assert_eq!(
        tokens("<P>Oi, <B>mundo</b>!</P>"),
        [
            open("p", &[]),
            text("Oi, "),
            open("b", &[]),
            text("mundo"),
            close("b"),
            text("!"),
            close("p"),
        ]
    );
}

#[test]
fn attributes_come_with_quoted_unquoted_and_empty_values() {
    assert_eq!(
        tokens(
            "<a HREF=\"/x?a=1&amp;b=2\" title='um \"dois\"' data-n=3 hidden>y</a><br/><img src=a.png />"
        ),
        [
            open(
                "a",
                &[
                    ("href", "/x?a=1&b=2"),
                    ("title", "um \"dois\""),
                    ("data-n", "3"),
                    ("hidden", ""),
                ]
            ),
            text("y"),
            close("a"),
            open("br", &[]),
            open("img", &[("src", "a.png")]),
        ]
    );
    assert_eq!(
        tokens("<a href = 'x' = >"),
        [open("a", &[("href", "x"), ("=", "")])]
    );
    assert_eq!(
        tokens("<a href=\"sem fim"),
        [open("a", &[("href", "sem fim")])]
    );
}

#[test]
fn comments_declarations_and_instructions_disappear() {
    assert_eq!(
        tokens("<!DOCTYPE html><!-- <p>não</p> --><?xml version=\"1.0\"?>a<!-- sem fim"),
        [text("a")]
    );
}

#[test]
fn a_less_than_sign_that_starts_no_tag_stays_in_the_text() {
    assert_eq!(
        tokens("1 < 2 e 3 <= 4 </ 5 <"),
        [text("1 < 2 e 3 <= 4 </ 5 <")]
    );
}

#[test]
fn raw_text_elements_keep_their_content_until_the_closing_tag() {
    assert_eq!(
        tokens("<script>if (a < b) { x = '<p>'; }</SCRIPT><style></style><title>a &amp; b"),
        [
            open("script", &[]),
            text("if (a < b) { x = '<p>'; }"),
            close("script"),
            open("style", &[]),
            text(""),
            close("style"),
            open("title", &[]),
            text("a &amp; b"),
        ]
    );
}

#[test]
fn entities_are_decoded_by_name_and_by_number() {
    assert_eq!(
        decode("a &lt;b&gt; &amp;&nbsp;&copy; &#65;&#x42;&#X43; &rarr;"),
        "a <b> &\u{a0}© ABC →"
    );
    assert!(matches!(decode("sem entidade"), Cow::Borrowed(_)));
}

#[test]
fn unknown_or_broken_entities_stay_as_they_came() {
    assert_eq!(
        decode("&desconhecida; &#xZZ; &#99999999; & solto &amp"),
        "&desconhecida; &#xZZ; &#99999999; & solto &amp"
    );
    let long = format!("&{};", "a".repeat(40));
    assert_eq!(decode(&long), long);
    assert_eq!(decode("&ééé;"), "&ééé;");
}
