// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! A tabela de padrões, o `allow`, os marcadores, o desempate e o mapa de posições (Seam 5).
//!
//! As amostras de token são sintéticas e montadas por partes, para nenhuma parecer um token
//! inteiro no código-fonte.

use serde_json::json;

use super::{
    Allowed, Label, MIN_LENGTH, Pattern, PatternError, REDACTED, Redactions, Rules, Source, Span,
    Unnamed,
};
use crate::{ContentBlock, HookEvent, HookNotice, HookNoticeKind};

fn sample(parts: &[&str]) -> String {
    parts.concat()
}

fn aws() -> String {
    sample(&["AKIA", "ABCDEFGHIJ234567"])
}

fn github() -> String {
    sample(&["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"])
}

fn github_pat() -> String {
    sample(&[
        "github_pat_",
        "11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ",
    ])
}

fn anthropic() -> String {
    sample(&[
        "sk-",
        "ant-",
        "api03-",
        "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe_dc-BA",
    ])
}

fn openai() -> String {
    sample(&["sk-", "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0FeDcBa"])
}

fn openai_project() -> String {
    sample(&["sk-", "proj-", "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2_Ji1Hg0Fe-DcBa"])
}

fn slack() -> String {
    sample(&["xox", "b-", "1234567890-0987654321-AbCdEfGhIjKl"])
}

fn google() -> String {
    sample(&["AIza", "SyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q"])
}

fn stripe() -> String {
    sample(&["sk_", "live_", "51Hx9Yw8Vu7Ts6Rq5Po4Nm3Lk"])
}

fn pem(kind: &str, body: &str) -> String {
    sample(&[
        "-----BEGIN ",
        kind,
        "-----\n",
        body,
        "\n-----END ",
        kind,
        "-----",
    ])
}

fn private_key() -> String {
    pem(
        "RSA PRIVATE KEY",
        "MIIEowIBAAKCAQEAx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe\nZx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0FeDcBa==",
    )
}

/// Um bloco PGP armado do tipo dado, `PRIVATE` ou `PUBLIC`, com o cabeçalho e o checksum.
fn pgp(kind: &str) -> String {
    sample(&[
        "-----BEGIN PGP ",
        kind,
        " KEY BLOCK-----\nComment: sintético\n\nlQOYBGXx9YwBCAC7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe\n",
        "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0FeDcBa\n=Ab3d\n-----END PGP ",
        kind,
        " KEY BLOCK-----",
    ])
}

fn redactions(secrets: &[(&str, &str)]) -> Redactions {
    let redactions = Redactions::new();
    redactions.replace_vault(
        secrets
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    redactions
}

fn with_rules(rules: Rules) -> Redactions {
    let redactions = Redactions::new();
    redactions.set_rules(rules);
    redactions
}

fn pattern(kind: &str, regex: &str) -> Pattern {
    Pattern::new(kind, regex).unwrap()
}

#[test]
fn each_builtin_type_is_redacted_without_registering_anything() {
    let redactions = Redactions::new();
    let cases = [
        (aws(), "aws-key"),
        (github(), "github-token"),
        (github_pat(), "github-token"),
        (anthropic(), "anthropic-key"),
        (openai(), "openai-key"),
        (openai_project(), "openai-key"),
        (slack(), "slack-token"),
        (google(), "google-api-key"),
        (stripe(), "stripe-key"),
        (private_key(), "private-key"),
    ];

    for (token, kind) in cases {
        assert_eq!(
            redactions.text(&format!("antes {token} depois")),
            format!("antes [redacted:{kind}] depois"),
            "{kind}"
        );
    }
}

#[test]
fn an_anthropic_key_is_never_an_openai_key_and_a_live_stripe_key_is_stripe() {
    let redactions = Redactions::new();
    // O corpo curto o bastante para só o `sk-` genérico alcançar o tamanho mínimo.
    let short_anthropic = sample(&["sk-", "ant-", "abcdefghij0123456"]);

    assert_eq!(redactions.text(&anthropic()), "[redacted:anthropic-key]");
    assert_eq!(
        redactions.text(&short_anthropic),
        "[redacted:anthropic-key]"
    );
    assert_eq!(redactions.text(&stripe()), "[redacted:stripe-key]");
}

#[test]
fn a_prefix_without_the_token_body_and_a_public_pem_block_are_not_redacted() {
    let redactions = Redactions::new();
    let untouched = [
        "ghp_".to_owned(),
        "o prefixo ghp_ sozinho".to_owned(),
        "github_pat_".to_owned(),
        "sk-learn".to_owned(),
        "use sk-ant- aqui".to_owned(),
        "sk_live_".to_owned(),
        "AKIA".to_owned(),
        sample(&["AKIA", "ABC123"]),
        "AIza curto".to_owned(),
        "xoxb-".to_owned(),
        "task-force-is-a-long-hyphenated-word".to_owned(),
        pem("PUBLIC KEY", "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA"),
        pem(
            "CERTIFICATE",
            "MIIDdzCCAl+gAwIBAgIEAgAAuTANBgkqhkiG9w0BAQUFADBa",
        ),
        sample(&["-----BEGIN ", "RSA PRIVATE KEY", "-----\nsem o fim"]),
    ];

    for text in untouched {
        assert_eq!(redactions.text(&text), text);
    }
}

#[test]
fn a_private_key_block_becomes_one_marker_from_begin_to_end() {
    let redactions = Redactions::new();
    let openssh = pem("OPENSSH PRIVATE KEY", "b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=");
    let text = format!("chave:\n{}\nfim\n{openssh}", private_key());

    assert_eq!(
        redactions.text(&text),
        "chave:\n[redacted:private-key]\nfim\n[redacted:private-key]"
    );
}

#[test]
fn a_pgp_private_key_block_becomes_one_marker_and_a_public_one_is_not_redacted() {
    let redactions = Redactions::new();
    let public = pgp("PUBLIC");
    let text = format!("chave:\n{}\nfim\n{public}", pgp("PRIVATE"));

    assert_eq!(
        redactions.text(&text),
        format!("chave:\n[redacted:private-key]\nfim\n{public}")
    );
}

#[test]
fn a_pgp_private_key_block_ends_only_at_its_own_end_line() {
    let redactions = Redactions::new();
    let unfinished = sample(&[
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\nlQOYBGXx9YwBCAC7\n",
        "-----END PGP PUBLIC KEY BLOCK-----",
    ]);

    assert_eq!(redactions.text(&unfinished), unfinished);
}

#[test]
fn named_values_patterns_and_provider_credentials_have_their_own_markers() {
    let redactions = redactions(&[("DEPLOY_TOKEN", "valor-do-deploy")]);
    let mut credentials = Unnamed::default();
    credentials.extend([anthropic()]);

    assert_eq!(
        redactions.text(&format!("valor-do-deploy e {}", aws())),
        "[redacted:DEPLOY_TOKEN] e [redacted:aws-key]"
    );
    assert_eq!(credentials.text(&anthropic()), REDACTED);
    assert_eq!(credentials.text(&aws()), aws());
}

#[test]
fn a_named_value_wins_a_pattern_on_the_same_stretch_and_the_marker_says_the_name() {
    let redactions = redactions(&[("GITHUB_TOKEN", &github())]);

    assert_eq!(
        redactions.text(&format!("token {}", github())),
        "token [redacted:GITHUB_TOKEN]"
    );
}

#[test]
fn on_overlap_the_stretch_that_starts_first_wins_and_then_the_longest() {
    // O valor com nome começa depois do padrão, dentro dele: vale o padrão.
    let inside = redactions(&[("TAIL", "IJ234567 resto")]);
    assert_eq!(
        inside.text(&format!("{} resto", aws())),
        "[redacted:aws-key] resto"
    );

    // O valor com nome começa antes do padrão: vale o valor, e o resto do padrão fica.
    let before = redactions(&[("HEAD", "chave=AKIA")]);
    assert_eq!(
        before.text(&format!("chave={}", aws())),
        "[redacted:HEAD]ABCDEFGHIJ234567"
    );

    // Os dois começam juntos: vale o mais longo, mesmo que seja o padrão.
    let prefix = redactions(&[("PREFIX", "AKIAABCDEFGH")]);
    assert_eq!(prefix.text(&aws()), "[redacted:aws-key]");
}

#[test]
fn the_minimum_length_holds_for_named_values_and_not_for_patterns() {
    let short = "x".repeat(MIN_LENGTH - 1);
    let redactions = redactions(&[("SHORT", &short)]);
    redactions.set_rules(Rules::new().with_patterns([pattern("pin", r"PIN\d{3}")]));

    assert_eq!(
        redactions.text(&format!("{short} PIN123")),
        format!("{short} [redacted:pin]")
    );
}

#[test]
fn the_position_map_says_the_label_and_both_stretches_without_the_value() {
    let redactions = redactions(&[("DEPLOY_TOKEN", "valor-do-deploy")]);
    let text = format!("a {} b valor-do-deploy", aws());

    let redacted = redactions.redact(&text);

    assert_eq!(
        redacted.text,
        "a [redacted:aws-key] b [redacted:DEPLOY_TOKEN]"
    );
    assert_eq!(
        redacted.spans,
        vec![
            Span {
                label: Label::Type("aws-key".to_owned()),
                original: 2..22,
                redacted: 2..20,
            },
            Span {
                label: Label::Name("DEPLOY_TOKEN".to_owned()),
                original: 25..40,
                redacted: 23..46,
            },
        ]
    );
    for span in &redacted.spans {
        assert!(text[span.original.clone()].len() >= MIN_LENGTH);
        assert!(redacted.text[span.redacted.clone()].starts_with("[redacted:"));
    }
    let shown = format!("{redacted:?}");
    assert!(!shown.contains("valor-do-deploy"), "{shown}");
    assert!(!shown.contains(&aws()), "{shown}");
    assert!(redactions.redact("nada").spans.is_empty());
}

#[test]
fn the_persons_patterns_are_redacted_with_their_type() {
    let redactions = with_rules(Rules::new().with_patterns([
        pattern("acme-token", r"acme_[0-9a-f]{8}"),
        pattern("ticket", r"TCK-\d+"),
    ]));

    assert_eq!(
        redactions.text("acme_0123abcd e TCK-42 e acme_xyz"),
        "[redacted:acme-token] e [redacted:ticket] e acme_xyz"
    );
}

#[test]
fn a_pattern_that_matches_the_empty_text_redacts_only_what_it_takes() {
    let redactions = with_rules(Rules::new().with_patterns([pattern("digits", r"\d*")]));

    assert_eq!(redactions.text("a 123 b"), "a [redacted:digits] b");
}

#[test]
fn allowing_a_type_stops_redacting_it_builtin_or_from_the_person() {
    let rules = Rules::new()
        .with_patterns([pattern("acme-token", r"acme_[0-9a-f]{8}")])
        .allowing([
            "pattern:aws-key".parse::<Allowed>().unwrap(),
            "pattern:acme-token".parse().unwrap(),
        ]);
    let redactions = with_rules(rules);

    let text = format!("{} {} acme_0123abcd", aws(), github());
    assert_eq!(
        redactions.text(&text),
        format!("{} [redacted:github-token] acme_0123abcd", aws())
    );
}

#[test]
fn allowing_a_name_frees_the_value_of_the_other_sources_and_not_the_vault() {
    let redactions = redactions(&[("DEBUG_TOKEN", "valor-do-cofre")]);
    redactions.replace_source(
        Source::Checkout,
        [("DEBUG_TOKEN".to_owned(), "valor-do-checkout".to_owned())],
    );
    redactions.replace_source(
        Source::Process,
        [("OTHER_TOKEN".to_owned(), "valor-do-processo".to_owned())],
    );
    redactions.set_rules(Rules::new().allowing(["env:DEBUG_TOKEN".parse().unwrap()]));

    assert_eq!(
        redactions.text("valor-do-cofre valor-do-checkout valor-do-processo"),
        "[redacted:DEBUG_TOKEN] valor-do-checkout [redacted:OTHER_TOKEN]"
    );
    assert_eq!(redactions.len(), 3);
}

#[test]
fn replacing_a_source_keeps_the_others() {
    let redactions = redactions(&[("COFRE", "valor-do-cofre")]);
    redactions.replace_source(
        Source::CredentialFiles,
        [("aws_session_token".to_owned(), "valor-da-sessao".to_owned())],
    );
    redactions.replace_vault([]);

    assert_eq!(
        redactions.text("valor-do-cofre valor-da-sessao"),
        "valor-do-cofre [redacted:aws_session_token]"
    );
}

#[test]
fn without_the_builtin_patterns_only_the_persons_stay() {
    let rules = Rules::new()
        .with_builtin(false)
        .with_patterns([pattern("acme-token", r"acme_[0-9a-f]{8}")]);
    let redactions = with_rules(rules);

    let text = format!("{} acme_0123abcd", aws());
    assert_eq!(
        redactions.text(&text),
        format!("{} [redacted:acme-token]", aws())
    );
}

#[test]
fn new_rules_replace_the_old_ones_in_every_clone() {
    let redactions = Redactions::new();
    let clone = redactions.clone();

    clone.set_rules(Rules::new().with_builtin(false));

    assert_eq!(redactions.text(&aws()), aws());
    redactions.set_rules(Rules::default());
    assert_eq!(clone.text(&aws()), "[redacted:aws-key]");
}

#[test]
fn a_pattern_needs_a_type_in_the_builtin_form_and_a_regex_that_compiles() {
    assert!(matches!(
        Pattern::new("Acme", "x"),
        Err(PatternError::Type { .. })
    ));
    for kind in ["", "acme_token", "-acme", "acme-", "acme--token", "açme"] {
        assert!(Pattern::new(kind, "x").is_err(), "{kind:?}");
    }
    assert!(matches!(
        Pattern::new("acme", "acme_[0-9"),
        Err(PatternError::Regex { .. })
    ));
    let error = Pattern::new("acme", "(").unwrap_err().to_string();
    assert!(!error.contains('\n'), "{error}");
    assert_eq!(pattern("acme-2", "x").kind(), "acme-2");
    assert!(Pattern::check_regex("a+").is_ok());
    assert!(Pattern::check_regex("a(").is_err());
    assert!(Pattern::is_type("aws-key"));
    assert!(!Pattern::is_type("AWS"));
}

#[test]
fn an_allowed_entry_needs_one_of_the_two_prefixes() {
    assert_eq!(
        "env:DEBUG_TOKEN".parse::<Allowed>().unwrap(),
        Allowed::Name("DEBUG_TOKEN".to_owned())
    );
    assert_eq!(
        "pattern:aws-key".parse::<Allowed>().unwrap(),
        Allowed::Type("aws-key".to_owned())
    );
    for entry in ["DEBUG_TOKEN", "env:", "pattern:", "jwt:x", "pattern:AWS"] {
        assert!(entry.parse::<Allowed>().is_err(), "{entry:?}");
    }
}

#[test]
fn the_blocks_hook_notices_and_settings_changes_have_the_patterns_redacted() {
    let redactions = Redactions::new();
    let token = aws();

    let blocks = redactions.blocks(vec![
        ContentBlock::Text {
            text: format!("use {token}"),
        },
        ContentBlock::ToolUse {
            id: "call-1".to_owned(),
            name: "terminal".to_owned(),
            input: json!({ "command": format!("export K={token}") }),
        },
    ]);
    let notice = redactions.hook_notice(HookNotice {
        event: HookEvent::PreToolUse,
        subject: None,
        hook: "aviso.sh".to_owned(),
        kind: HookNoticeKind::Message,
        text: format!("o token é {token}"),
    });

    assert_eq!(
        blocks,
        vec![
            ContentBlock::Text {
                text: "use [redacted:aws-key]".to_owned(),
            },
            ContentBlock::ToolUse {
                id: "call-1".to_owned(),
                name: "terminal".to_owned(),
                input: json!({ "command": "export K=[redacted:aws-key]" }),
            },
        ]
    );
    assert_eq!(notice.text, "o token é [redacted:aws-key]");
}
