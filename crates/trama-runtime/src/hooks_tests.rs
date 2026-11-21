// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsString;
use std::path::Path;

use super::environment;

fn vars(pairs: &[(&str, &str)]) -> impl Iterator<Item = (OsString, OsString)> {
    pairs
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect::<Vec<_>>()
        .into_iter()
}

#[test]
fn a_hook_starts_without_the_provider_credentials_and_with_the_runtime_home() {
    let process = vars(&[
        ("PATH", "/usr/bin:/bin"),
        ("ANTHROPIC_API_KEY", "sk-ant"),
        ("OPENAI_API_KEY", "sk-openai"),
        ("HOME", "/home/real"),
        ("LANG", "pt_BR.UTF-8"),
    ]);

    let environment = environment(process, Some(Path::new("/home/teste")));

    assert_eq!(
        environment,
        [
            (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
            (OsString::from("LANG"), OsString::from("pt_BR.UTF-8")),
            (OsString::from("HOME"), OsString::from("/home/teste")),
        ]
    );
}

#[test]
fn without_a_runtime_home_the_hook_keeps_the_home_of_the_process() {
    let environment = environment(vars(&[("HOME", "/home/real")]), None);

    assert_eq!(
        environment,
        [(OsString::from("HOME"), OsString::from("/home/real"))]
    );
}
