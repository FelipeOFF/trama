// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! O redator incremental: o texto que chega aos pedaços sai redigido como sairia inteiro, sem
//! nenhum pedaço de um segredo partido entre dois pedaços.
//!
//! As amostras de token são sintéticas e montadas por partes, para nenhuma parecer um token
//! inteiro no código-fonte.

use super::{Allowed, Pattern, Redactions, Rules, Stream};

const VALUE: &str = "valor-do-cofre-0123456789";

fn redactions(secrets: &[(&str, &str)]) -> Redactions {
    let redactions = Redactions::new();
    redactions.replace_vault(
        secrets
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    redactions
}

fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

fn aws() -> String {
    ["AKIA", "ABCDEFGHIJ234567"].concat()
}

fn pem() -> String {
    [
        "-----BEGIN ",
        "PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\nbm90LWEtcmVhbC1rZXk=\n",
        "-----END PRIVATE KEY-----",
    ]
    .concat()
}

fn pgp() -> String {
    [
        "-----BEGIN PGP ",
        "PRIVATE KEY BLOCK-----\n\nlQOYBGXx9YwBCAC7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe\n=Ab3d\n",
        "-----END PGP PRIVATE KEY BLOCK-----",
    ]
    .concat()
}

/// O texto passado aos pedaços, com cada corte, e o que saiu de cada pedaço e do fim.
fn streamed(redactions: &Redactions, pieces: &[&str]) -> Vec<String> {
    let mut stream = redactions.stream();
    let mut out: Vec<String> = pieces.iter().map(|piece| stream.push(piece)).collect();
    out.push(stream.finish());
    out
}

/// Os cortes do texto em dois, em cada fronteira de caractere.
fn halves(text: &str) -> impl Iterator<Item = (&str, &str)> {
    (0..=text.len())
        .filter(|at| text.is_char_boundary(*at))
        .map(|at| text.split_at(at))
}

#[test]
fn a_vault_value_split_between_two_pieces_comes_out_as_one_marker() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let text = format!("o token é {VALUE}, guarde.");

    for (first, second) in halves(&text) {
        let out = streamed(&redactions, &[first, second]);

        assert_eq!(out.concat(), "o token é [redacted:API_TOKEN], guarde.");
        for piece in &out {
            let leaked = VALUE
                .as_bytes()
                .windows(4)
                .any(|part| piece.contains(std::str::from_utf8(part).unwrap()));
            assert!(
                !leaked,
                "o pedaço {piece:?} traz parte do valor, no corte {first:?}"
            );
        }
    }
}

#[test]
fn a_token_found_by_pattern_split_between_two_pieces_comes_out_as_one_marker() {
    let redactions = Redactions::new();
    let token = github();
    let text = format!("use {token} aqui");

    for (first, second) in halves(&text) {
        let out = streamed(&redactions, &[first, second]);

        assert_eq!(out.concat(), "use [redacted:github-token] aqui");
        assert!(
            out.iter().all(|piece| !piece.contains("ghp_")),
            "{out:?} no corte {first:?}"
        );
    }
}

#[test]
fn the_text_split_anywhere_comes_out_as_the_whole_text_redacted() {
    let redactions = redactions(&[("API_TOKEN", VALUE), ("OUTRO", "outro-segredo-longo")]);
    let text = format!(
        "a {VALUE} b {} c {} d foo{} e {}\nfim outro-segredo-longo",
        github(),
        aws(),
        aws(),
        pem()
    );
    let whole = redactions.text(&text).into_owned();

    for (first, second) in halves(&text) {
        assert_eq!(
            streamed(&redactions, &[first, second]).concat(),
            whole,
            "corte {first:?}"
        );
    }
    let chars: Vec<String> = text.chars().map(String::from).collect();
    let pieces: Vec<&str> = chars.iter().map(String::as_str).collect();
    assert_eq!(streamed(&redactions, &pieces).concat(), whole);
}

#[test]
fn a_text_that_cannot_start_a_secret_comes_out_right_away() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let mut stream = redactions.stream();

    assert_eq!(stream.push("nada para esconder "), "nada para esconder ");
    assert_eq!(stream.held(), 0);
    assert_eq!(stream.finish(), "");
}

#[test]
fn a_letter_inside_a_word_does_not_start_a_token_that_begins_at_a_word_boundary() {
    let redactions = Redactions::new();
    let mut stream = redactions.stream();

    assert_eq!(stream.push("as pessoas"), "as pessoas");
    assert_eq!(stream.held(), 0);
    assert_eq!(stream.push(" s"), " ");
    assert_eq!(stream.held(), 1);
    assert_eq!(stream.push("im"), "sim");
}

#[test]
fn a_possible_start_of_a_value_is_held_up_to_the_longest_value() {
    let redactions = redactions(&[("API_TOKEN", VALUE), ("CURTO", "curto-12")]);
    let mut stream = redactions.stream();

    assert_eq!(stream.push("antes valor-do-cofre"), "antes ");
    assert_eq!(stream.held(), "valor-do-cofre".len());
    assert!(stream.held() < VALUE.len());

    assert_eq!(stream.push("-mas-não"), "valor-do-cofre-mas-não");
    assert_eq!(stream.held(), 0);
}

#[test]
fn a_pem_block_is_held_up_to_its_end_line() {
    let redactions = Redactions::new();
    let block = pem();
    let mut stream = redactions.stream();
    let mut out = stream.push("chave:\n");
    for line in block.split_inclusive('\n') {
        let piece = stream.push(line);
        assert!(!piece.contains("MIIE"), "{piece:?}");
        out.push_str(&piece);
    }
    out.push_str(&stream.push("\ndepois"));
    out.push_str(&stream.finish());

    assert_eq!(out, "chave:\n[redacted:private-key]\ndepois");
}

#[test]
fn a_pgp_private_key_block_split_anywhere_comes_out_as_one_marker() {
    let redactions = Redactions::new();
    let text = format!("chave:\n{}\ndepois", pgp());

    for (first, second) in halves(&text) {
        assert_eq!(
            streamed(&redactions, &[first, second]).concat(),
            "chave:\n[redacted:private-key]\ndepois",
            "corte {first:?}"
        );
    }
}

#[test]
fn a_pem_block_longer_than_16_kib_is_held_up_to_its_end_line() {
    let redactions = Redactions::new();
    let mut stream = redactions.stream();
    let mut out = stream.push("chave:\n-----BEGIN PRIVATE KEY-----\n");
    let filler = "A".repeat(64);
    for _ in 0..(20 * 1024 / filler.len()) {
        out.push_str(&stream.push(&filler));
    }
    assert_eq!(out, "chave:\n", "nada do bloco sai antes do END");
    out.push_str(&stream.push("\n-----END PRIVATE KEY-----\ndepois"));
    out.push_str(&stream.finish());

    assert_eq!(out, "chave:\n[redacted:private-key]\ndepois");
}

#[test]
fn past_the_ceiling_an_open_block_comes_out_as_its_marker_and_the_rest_is_dropped_to_its_end() {
    let redactions = Redactions::new();
    let mut stream = redactions.stream();
    let mut out = stream.push("chave:\n-----BEGIN PRIVATE KEY-----\n");
    let filler = "B".repeat(4096);
    for _ in 0..(super::PEM_HOLD / filler.len() + 2) {
        out.push_str(&stream.push(&filler));
    }
    assert_eq!(out, "chave:\n[redacted:private-key]");
    assert!(stream.held() < super::PEM_HOLD, "{}", stream.held());

    out.push_str(&stream.push("BBBB\n-----END PRIV"));
    out.push_str(&stream.push("ATE KEY-----\ndepois"));
    out.push_str(&stream.finish());

    assert_eq!(out, "chave:\n[redacted:private-key]\ndepois");
}

#[test]
fn a_block_past_the_ceiling_that_never_ends_leaves_only_its_marker() {
    let redactions = Redactions::new();
    let ends: [fn(&mut Stream) -> String; 2] = [Stream::finish, Stream::abort];
    for end in ends {
        let mut stream = redactions.stream();
        let mut out = stream.push("-----BEGIN PGP PRIVATE KEY BLOCK-----\n");
        out.push_str(&stream.push(&"C".repeat(super::PEM_HOLD + 1)));
        out.push_str(&stream.push("mais do bloco"));
        out.push_str(&end(&mut stream));

        assert_eq!(out, "[redacted:private-key]");
    }
}

#[test]
fn the_end_of_the_stream_turns_an_open_block_into_its_marker() {
    let redactions = Redactions::new();
    let mut stream = redactions.stream();
    let key = &pem()[..60];

    let mut out = stream.push(&format!("chave:\n{key}"));
    out.push_str(&stream.finish());

    assert_eq!(out, "chave:\n[redacted:private-key]");
}

#[test]
fn the_end_lets_go_of_what_was_held_redacted() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let mut stream = redactions.stream();

    assert_eq!(stream.push("fim valor-do"), "fim ");
    assert_eq!(stream.finish(), "valor-do");
    assert_eq!(stream.held(), 0);
}

#[test]
fn an_abort_turns_a_held_start_of_a_value_into_its_marker() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let mut stream = redactions.stream();

    assert_eq!(stream.push("cortado em valor-do"), "cortado em ");
    assert_eq!(stream.abort(), "[redacted:API_TOKEN]");
    assert_eq!(
        redactions.partial("cortado em valor-do"),
        "cortado em [redacted:API_TOKEN]"
    );
    assert_eq!(redactions.partial("sem nada"), "sem nada");
}

#[test]
fn an_abort_turns_a_held_start_of_a_token_or_of_a_private_key_into_its_marker() {
    let redactions = Redactions::new();
    let token = &github()[..20];
    let key = &pem()[..60];

    assert_eq!(
        redactions.partial(&format!("cortado em {token}")),
        "cortado em [redacted:github-token]"
    );
    assert_eq!(
        redactions.partial(&format!("a chave:\n{key}")),
        "a chave:\n[redacted:private-key]"
    );
    let mut stream = redactions.byte_stream();
    let mut out = stream.push(format!("saída {token}").as_bytes());
    out.extend(stream.abort());
    assert_eq!(out, b"sa\xc3\xadda [redacted:github-token]");
}

#[test]
fn an_abort_keeps_a_whole_token_and_redacts_only_the_start_after_it() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let text = format!("{} e valor-do", github());

    assert_eq!(
        redactions.partial(&text),
        "[redacted:github-token] e [redacted:API_TOKEN]"
    );
}

#[test]
fn the_stream_follows_the_rules_of_the_set() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    redactions.set_rules(
        Rules::new()
            .allowing([Allowed::Type("github-token".to_owned())])
            .with_patterns([Pattern::new("interno", r"\bint_[a-z]{10}\b").unwrap()]),
    );
    let text = format!("{} e int_abcdefghij e {VALUE}", github());

    for halves in halves(&text) {
        assert_eq!(
            streamed(&redactions, &<[&str; 2]>::from(halves)).concat(),
            format!("{} e [redacted:interno] e [redacted:API_TOKEN]", github()),
        );
    }
}

#[test]
fn bytes_split_inside_a_character_or_a_secret_come_out_whole_and_redacted() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let text = format!("ação {VALUE} não");
    let bytes = text.as_bytes();

    for at in 0..=bytes.len() {
        let mut stream = redactions.byte_stream();
        let mut out = stream.push(&bytes[..at]);
        out.extend(stream.push(&bytes[at..]));
        out.extend(stream.finish());

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "ação [redacted:API_TOKEN] não"
        );
    }
}

#[test]
fn bytes_that_are_not_text_pass_through() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let mut stream = redactions.byte_stream();
    let mut out = stream.push(b"a\xff");
    out.extend(stream.push(VALUE.as_bytes()));
    out.extend(stream.push(b"\xfe\xe2\x82"));
    out.extend(stream.finish());

    assert_eq!(out, b"a\xff[redacted:API_TOKEN]\xfe\xe2\x82");
}

#[test]
fn a_pattern_with_groups_and_alternatives_is_held_until_it_is_decided() {
    let redactions = Redactions::new();
    redactions.set_rules(
        Rules::new().with_patterns([Pattern::new("interno", r"(int|ext)_(?:[a-z]{10})").unwrap()]),
    );
    let text = "use ext_abcdefghij agora";

    for halves in halves(text) {
        assert_eq!(
            streamed(&redactions, &<[&str; 2]>::from(halves)).concat(),
            "use [redacted:interno] agora",
        );
    }
}

#[test]
fn the_debug_of_a_stream_shows_only_how_much_it_holds() {
    let redactions = redactions(&[("API_TOKEN", VALUE)]);
    let mut stream = redactions.stream();
    stream.push("valor-do");

    let shown = format!("{stream:?}");

    assert!(shown.contains("held: 8"), "{shown}");
    assert!(!shown.contains("valor"), "{shown}");
}
