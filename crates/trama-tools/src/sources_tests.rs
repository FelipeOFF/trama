#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use super::{DiskSources, is_secret_name};

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn a_secret_name_has_a_secret_word_in_any_case_and_separator() {
    for secret in [
        "GITHUB_TOKEN",
        "dbPassword",
        "APIKey",
        "aws-secret-access-key",
        "PRIVATE_KEYS",
        "Authorization",
        "x2Credentials",
    ] {
        assert!(is_secret_name(secret), "{secret}");
    }
    for plain in ["PORT", "NODE_ENV", "TOKENIZER", "MONKEY", "keyboard", ""] {
        assert!(!is_secret_name(plain), "{plain}");
    }
}

#[test]
fn the_checkout_gives_the_secret_names_of_each_env_file_and_of_the_mise_env_table() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(&root.join(".env"), "API_TOKEN=do-env\nPORT=3000\n");
    write(&root.join(".env.local"), "DB_PASSWORD='do-local'\n");
    write(
        &root.join("mise.toml"),
        "[env]\nMISE_SECRET = \"do-mise\"\nDEBUG = \"1\"\nNUMBER_KEY = 3\n[tools]\nnode = \"22\"\n",
    );
    write(&root.join("envrc"), "OTHER_TOKEN=fora\n");
    let sources = DiskSources::default();

    let values = sources.checkout(&[root.to_path_buf()]);

    assert_eq!(
        values,
        [
            (root.join(".env"), pairs(&[("API_TOKEN", "do-env")])),
            (
                root.join(".env.local"),
                pairs(&[("DB_PASSWORD", "do-local")])
            ),
            (root.join("mise.toml"), pairs(&[("MISE_SECRET", "do-mise")])),
        ]
    );
}

#[test]
fn a_mise_toml_that_does_not_parse_or_has_no_env_table_gives_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken");
    let plain = dir.path().join("plain");
    write(
        &broken.join("mise.toml"),
        "[env]\nAPI_TOKEN = \"x\"\n[env\n",
    );
    write(&plain.join("mise.toml"), "[tools]\nnode = \"22\"\n");

    let values = DiskSources::default().checkout(&[broken.clone(), plain.clone()]);

    assert_eq!(
        values,
        [
            (broken.join("mise.toml"), Vec::new()),
            (plain.join("mise.toml"), Vec::new()),
        ]
    );
}

#[test]
fn the_checkout_keeps_the_dirs_already_seen_and_follows_changed_and_removed_files() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    write(&first.join(".env"), "FIRST_TOKEN=um\n");
    write(&second.join(".env"), "SECOND_TOKEN=dois\n");
    let sources = DiskSources::default();
    sources.checkout(std::slice::from_ref(&first));

    write(&first.join(".env"), "FIRST_TOKEN=outro-valor-maior\n");
    let values = sources.checkout(std::slice::from_ref(&second));
    assert_eq!(
        values,
        [
            (
                first.join(".env"),
                pairs(&[("FIRST_TOKEN", "outro-valor-maior")])
            ),
            (second.join(".env"), pairs(&[("SECOND_TOKEN", "dois")])),
        ]
    );

    fs::remove_file(first.join(".env")).unwrap();
    assert_eq!(
        sources.checkout(&[]),
        [(second.join(".env"), pairs(&[("SECOND_TOKEN", "dois")]))]
    );
}

#[test]
fn only_the_secret_fields_of_the_credential_files_of_the_home_count() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write(
        &home.join(".aws/credentials"),
        "[default]\naws_access_key_id = AKIAEXEMPLO\naws_secret_access_key = segredo-aws\n\
         ; comentário\n[outro]\naws_session_token = sessao-aws\n",
    );
    write(
        &home.join(".docker/config.json"),
        r#"{"auths": {"registry": {"auth": "auth-docker", "identitytoken": "id-docker", "email": "a@b"}}}"#,
    );
    write(
        &home.join(".config/gh/hosts.yml"),
        "github.com:\n  user: alguem\n  oauth_token: token-gh\n",
    );
    write(
        &home.join(".npmrc"),
        "registry=https://registry.npmjs.org/\n//registry.npmjs.org/:_authToken=\"token-npm\"\n\
         _password='senha-npm'\n",
    );
    write(
        &home.join(".netrc"),
        "machine example.com login alguem password senha-netrc # comentário password nao\n\
         macdef init\npassword dentro-da-macro\n\ndefault login outro password senha-default\n",
    );

    let values = DiskSources::default().credentials(home);

    assert_eq!(
        values,
        [
            (
                home.join(".aws/credentials"),
                pairs(&[
                    ("aws_secret_access_key", "segredo-aws"),
                    ("aws_session_token", "sessao-aws"),
                ])
            ),
            (
                home.join(".docker/config.json"),
                pairs(&[("auth", "auth-docker"), ("identitytoken", "id-docker")])
            ),
            (
                home.join(".config/gh/hosts.yml"),
                pairs(&[("oauth_token", "token-gh")])
            ),
            (
                home.join(".npmrc"),
                pairs(&[("_authToken", "token-npm"), ("_password", "senha-npm")])
            ),
            (
                home.join(".netrc"),
                pairs(&[("password", "senha-netrc"), ("password", "senha-default")])
            ),
        ]
    );
}

#[test]
fn a_credential_file_that_is_missing_or_does_not_parse_gives_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write(&home.join(".docker/config.json"), "{ quebrado");
    write(&home.join(".config/gh/hosts.yml"), "- [quebrado");

    let values = DiskSources::default().credentials(home);

    assert!(
        values.iter().all(|(_, values)| values.is_empty()),
        "{values:?}"
    );
    assert_eq!(values.len(), 5);
}
