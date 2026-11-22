//! As credenciais da pessoa: guardadas cifradas numa pasta, com a chave de cifra numa fonte
//! trocável, e resolvidas com as variáveis de ambiente e o `auth.json` do `OpenCode` na frente ou
//! atrás do que está guardado.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::HashMap;

use common::MemoryKey;
use trama_core::Timestamp;
use trama_llm::credentials::{
    self, Credential, CredentialError, Credentials, OAuthTokens, ProviderId, Resolved, Source,
};

#[test]
fn a_stored_key_is_read_back_by_the_next_session() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    Credentials::new(dir.path(), keys.clone())
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();

    let later = Credentials::new(dir.path(), keys);

    assert_eq!(
        later.get(&ProviderId::Anthropic).unwrap(),
        Some(Credential::api_key("sk-ant-guardada"))
    );
}

#[test]
fn the_file_on_disk_has_no_credential_in_plain_text() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    credentials
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-segredo-42"),
        )
        .unwrap();

    assert_eq!(credentials.path().parent(), Some(dir.path()));
    let bytes = std::fs::read(credentials.path()).unwrap();
    assert!(!contains(&bytes, b"sk-ant-segredo-42"));
    assert!(!contains(&bytes, b"api_key"));
}

#[test]
fn subscription_tokens_are_kept_with_expiry_and_account() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let tokens = OAuthTokens::new("rt-chatgpt-secreto")
        .with_access(
            "at-chatgpt-secreto",
            Some(Timestamp::from_millis(1_790_000_000_000)),
        )
        .with_account("acct-123");
    let credentials = Credentials::new(dir.path(), keys.clone());
    credentials
        .set(&ProviderId::ChatGpt, Credential::OAuth(tokens))
        .unwrap();

    let stored = Credentials::new(dir.path(), keys)
        .get(&ProviderId::ChatGpt)
        .unwrap();

    let Some(Credential::OAuth(tokens)) = stored else {
        panic!("a credencial guardada não é de login: {stored:?}");
    };
    assert_eq!(tokens.refresh_token, "rt-chatgpt-secreto");
    assert_eq!(tokens.access_token.as_deref(), Some("at-chatgpt-secreto"));
    assert_eq!(
        tokens.expires_at,
        Some(Timestamp::from_millis(1_790_000_000_000))
    );
    assert_eq!(tokens.account_id.as_deref(), Some("acct-123"));
    let bytes = std::fs::read(credentials.path()).unwrap();
    assert!(!contains(&bytes, b"rt-chatgpt-secreto"));
    assert!(!contains(&bytes, b"at-chatgpt-secreto"));
}

#[test]
fn removing_one_provider_keeps_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys.clone());
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();
    credentials
        .set(
            &ProviderId::ChatGpt,
            Credential::OAuth(OAuthTokens::new("rt-1")),
        )
        .unwrap();

    credentials.remove(&ProviderId::Anthropic).unwrap();

    let later = Credentials::new(dir.path(), keys);
    assert_eq!(later.get(&ProviderId::Anthropic).unwrap(), None);
    assert_eq!(
        later.get(&ProviderId::ChatGpt).unwrap(),
        Some(Credential::OAuth(OAuthTokens::new("rt-1")))
    );
}

#[test]
fn every_provider_has_its_own_slot() {
    let providers = [
        ProviderId::Anthropic,
        ProviderId::OpenAi,
        ProviderId::Google,
        ProviderId::OpenRouter,
        ProviderId::OpenCodeZen,
        ProviderId::OpenCodeGo,
        ProviderId::ChatGpt,
        ProviderId::Grok,
        ProviderId::Copilot,
        ProviderId::TypeSafe,
        ProviderId::Custom("ollama".to_owned()),
        ProviderId::Custom("litellm".to_owned()),
    ];
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys.clone());
    for (n, provider) in providers.iter().enumerate() {
        credentials
            .set(provider, Credential::api_key(format!("chave-{n}")))
            .unwrap();
    }

    let later = Credentials::new(dir.path(), keys);
    for (n, provider) in providers.iter().enumerate() {
        assert_eq!(
            later.get(provider).unwrap(),
            Some(Credential::api_key(format!("chave-{n}"))),
            "{provider:?}"
        );
    }
}

#[test]
fn saves_at_the_same_time_do_not_lose_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = std::sync::Arc::new(Credentials::new(dir.path(), MemoryKey::empty()));

    let threads: Vec<_> = (0..16)
        .map(|n| {
            let credentials = credentials.clone();
            std::thread::spawn(move || {
                credentials
                    .set(
                        &ProviderId::Custom(format!("p{n}")),
                        Credential::api_key(format!("chave-{n}")),
                    )
                    .unwrap();
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }

    for n in 0..16 {
        assert_eq!(
            credentials
                .get(&ProviderId::Custom(format!("p{n}")))
                .unwrap(),
            Some(Credential::api_key(format!("chave-{n}"))),
            "p{n}"
        );
    }
}

#[test]
fn debug_output_does_not_show_secrets() {
    let key = Credential::api_key("sk-ant-nao-mostre");
    let tokens = Credential::OAuth(
        OAuthTokens::new("rt-nao-mostre")
            .with_access("at-nao-mostre", None)
            .with_account("acct-1"),
    );
    let resolved = Resolved {
        credential: key.clone(),
        source: Source::Stored,
    };

    let shown = format!("{key:?} {tokens:?} {resolved:?}");

    assert!(!shown.contains("nao-mostre"), "{shown}");
    assert!(shown.contains("acct-1"), "{shown}");
}

#[test]
fn removing_from_nothing_creates_neither_file_nor_key() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys.clone());

    credentials.remove(&ProviderId::Anthropic).unwrap();

    assert_eq!(credentials.get(&ProviderId::Anthropic).unwrap(), None);
    assert!(!credentials.path().exists());
    assert_eq!(keys.key(), None);
}

#[test]
fn settings_that_do_not_decrypt_are_unavailable_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::with([1; 32]));
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();
    let before = std::fs::read(credentials.path()).unwrap();

    let other_key = Credentials::new(dir.path(), MemoryKey::with([2; 32]));

    let error = other_key.get(&ProviderId::Anthropic).unwrap_err();
    assert!(
        matches!(error, CredentialError::Undecryptable { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("não decifram"), "{error}");
    let error = other_key
        .set(
            &ProviderId::ChatGpt,
            Credential::OAuth(OAuthTokens::new("rt")),
        )
        .unwrap_err();
    assert!(
        matches!(error, CredentialError::Undecryptable { .. }),
        "{error:?}"
    );
    let error = other_key.remove(&ProviderId::Anthropic).unwrap_err();
    assert!(
        matches!(error, CredentialError::Undecryptable { .. }),
        "{error:?}"
    );
    assert_eq!(std::fs::read(credentials.path()).unwrap(), before);
}

#[test]
fn an_altered_file_does_not_decrypt() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys);
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();
    let mut bytes = std::fs::read(credentials.path()).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(credentials.path(), &bytes).unwrap();

    let error = credentials.get(&ProviderId::Anthropic).unwrap_err();

    assert!(
        matches!(error, CredentialError::Undecryptable { .. }),
        "{error:?}"
    );
    assert_eq!(std::fs::read(credentials.path()).unwrap(), bytes);
}

#[test]
fn settings_without_their_key_in_the_keychain_are_unavailable_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys.clone());
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();
    let before = std::fs::read(credentials.path()).unwrap();
    keys.forget();

    let error = credentials.get(&ProviderId::Anthropic).unwrap_err();
    assert!(
        matches!(error, CredentialError::MissingKey { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("keychain"), "{error}");
    let error = credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-2"))
        .unwrap_err();
    assert!(
        matches!(error, CredentialError::MissingKey { .. }),
        "{error:?}"
    );
    assert_eq!(
        keys.key(),
        None,
        "uma chave nova deixaria o arquivo antigo sem volta"
    );
    assert_eq!(std::fs::read(credentials.path()).unwrap(), before);
}

#[test]
fn a_keychain_that_refuses_leaves_the_credentials_unavailable_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys.clone());
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();
    keys.fail_with("o acesso ao keychain foi negado");

    let error = credentials.get(&ProviderId::Anthropic).unwrap_err();

    assert!(matches!(error, CredentialError::Keychain(_)), "{error:?}");
    assert!(
        error
            .to_string()
            .contains("o acesso ao keychain foi negado"),
        "{error}"
    );
    assert!(credentials.path().exists());
}

#[test]
fn the_first_save_creates_the_key_once_and_reads_do_not_create_it() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKey::empty();
    let credentials = Credentials::new(dir.path(), keys.clone());

    assert_eq!(credentials.get(&ProviderId::Anthropic).unwrap(), None);
    assert_eq!(keys.stores(), 0);
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();
    credentials
        .set(
            &ProviderId::ChatGpt,
            Credential::OAuth(OAuthTokens::new("rt")),
        )
        .unwrap();

    assert_eq!(keys.stores(), 1);
    assert_ne!(keys.key(), None);
}

#[test]
fn a_file_from_a_newer_format_is_unavailable_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::with([1; 32]));
    let planted = [vec![2u8], vec![0; 64]].concat();
    std::fs::write(credentials.path(), &planted).unwrap();

    let error = credentials.get(&ProviderId::Anthropic).unwrap_err();
    assert!(
        matches!(
            error,
            CredentialError::UnsupportedVersion { version: 2, .. }
        ),
        "{error:?}"
    );
    let error = credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap_err();
    assert!(
        matches!(error, CredentialError::UnsupportedVersion { .. }),
        "{error:?}"
    );
    assert_eq!(std::fs::read(credentials.path()).unwrap(), planted);
}

#[test]
fn each_environment_variable_goes_ahead_of_what_is_stored() {
    let cases = [
        (ProviderId::Anthropic, "ANTHROPIC_API_KEY"),
        (ProviderId::OpenAi, "OPENAI_API_KEY"),
        (ProviderId::Google, "GEMINI_API_KEY"),
        (ProviderId::OpenRouter, "OPENROUTER_API_KEY"),
        (ProviderId::OpenCodeGo, "OPENCODE_GO_API_KEY"),
        (ProviderId::Copilot, "GH_COPILOT_TOKEN"),
        (ProviderId::Copilot, "GITHUB_COPILOT_TOKEN"),
        (ProviderId::TypeSafe, "TYPESAFE_API_KEY"),
    ];
    for (provider, variable) in cases {
        let dir = tempfile::tempdir().unwrap();
        let credentials = Credentials::new(dir.path(), MemoryKey::empty())
            .with_env(env(&[(variable, "chave-do-ambiente")]));
        credentials
            .set(&provider, Credential::api_key("chave-guardada"))
            .unwrap();

        assert_eq!(
            credentials.resolve(&provider).unwrap(),
            Some(Resolved {
                credential: Credential::api_key("chave-do-ambiente"),
                source: Source::Environment(variable),
            }),
            "{variable}"
        );
    }
}

#[test]
fn gh_copilot_token_goes_ahead_of_github_copilot_token() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty()).with_env(env(&[
        ("GITHUB_COPILOT_TOKEN", "do-github"),
        ("GH_COPILOT_TOKEN", "do-gh"),
    ]));

    let resolved = credentials.resolve(&ProviderId::Copilot).unwrap().unwrap();

    assert_eq!(resolved.credential, Credential::api_key("do-gh"));
    assert_eq!(resolved.source, Source::Environment("GH_COPILOT_TOKEN"));
}

#[test]
fn without_the_variable_the_stored_credential_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty()).with_env(env(&[
        ("OPENAI_API_KEY", "de-outro-provider"),
        ("ANTHROPIC_API_KEY", "   "),
    ]));
    credentials
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();

    assert_eq!(
        credentials.resolve(&ProviderId::Anthropic).unwrap(),
        Some(Resolved {
            credential: Credential::api_key("sk-ant-guardada"),
            source: Source::Stored,
        })
    );
    assert_eq!(credentials.resolve(&ProviderId::ChatGpt).unwrap(), None);
}

#[test]
fn a_variable_is_read_without_the_spaces_around_it() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(env(&[("ANTHROPIC_API_KEY", " sk-ant-env\n")]));

    let resolved = credentials
        .resolve(&ProviderId::Anthropic)
        .unwrap()
        .unwrap();

    assert_eq!(resolved.credential, Credential::api_key("sk-ant-env"));
}

#[test]
fn a_variable_works_even_when_the_settings_do_not_decrypt() {
    let dir = tempfile::tempdir().unwrap();
    Credentials::new(dir.path(), MemoryKey::with([1; 32]))
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::with([2; 32]))
        .with_env(env(&[("ANTHROPIC_API_KEY", "sk-ant-env")]));

    let resolved = credentials
        .resolve(&ProviderId::Anthropic)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.source, Source::Environment("ANTHROPIC_API_KEY"));
    let error = credentials.resolve(&ProviderId::OpenAi).unwrap_err();
    assert!(
        matches!(error, CredentialError::Undecryptable { .. }),
        "{error:?}"
    );
}

#[test]
fn without_an_environment_no_variable_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());

    assert_eq!(credentials.resolve(&ProviderId::Anthropic).unwrap(), None);
}

#[test]
fn opencode_keys_come_from_the_cli_auth_file() {
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(
        &auth,
        r#"{
            "opencode": { "type": "api", "key": "zen-do-cli" },
            "opencode-go": { "type": "api", "key": " go-do-cli\n" },
            "anthropic": { "type": "api", "key": "sk-ant-do-cli" }
        }"#,
    )
    .unwrap();
    let credentials =
        Credentials::new(dir.path(), MemoryKey::empty()).with_opencode_auth_files([auth.clone()]);

    assert_eq!(
        credentials.resolve(&ProviderId::OpenCodeZen).unwrap(),
        Some(Resolved {
            credential: Credential::api_key("zen-do-cli"),
            source: Source::OpenCodeCli(auth.clone()),
        })
    );
    assert_eq!(
        credentials.resolve(&ProviderId::OpenCodeGo).unwrap(),
        Some(Resolved {
            credential: Credential::api_key("go-do-cli"),
            source: Source::OpenCodeCli(auth),
        })
    );
    assert_eq!(credentials.resolve(&ProviderId::Anthropic).unwrap(), None);
}

#[test]
fn a_variable_and_a_stored_key_go_ahead_of_the_opencode_cli() {
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(
        &auth,
        r#"{ "opencode": { "type": "api", "key": "zen-do-cli" },
             "opencode-go": { "type": "api", "key": "go-do-cli" } }"#,
    )
    .unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(env(&[("OPENCODE_GO_API_KEY", "go-do-ambiente")]))
        .with_opencode_auth_files([auth]);
    credentials
        .set(
            &ProviderId::OpenCodeZen,
            Credential::api_key("zen-guardada"),
        )
        .unwrap();

    let zen = credentials
        .resolve(&ProviderId::OpenCodeZen)
        .unwrap()
        .unwrap();
    let go = credentials
        .resolve(&ProviderId::OpenCodeGo)
        .unwrap()
        .unwrap();

    assert_eq!(zen.credential, Credential::api_key("zen-guardada"));
    assert_eq!(zen.source, Source::Stored);
    assert_eq!(go.credential, Credential::api_key("go-do-ambiente"));
    assert_eq!(go.source, Source::Environment("OPENCODE_GO_API_KEY"));
}

#[test]
fn the_first_cli_file_with_the_key_wins_and_unreadable_ones_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.json");
    let broken = dir.path().join("broken.json");
    let login_only = dir.path().join("login.json");
    let first = dir.path().join("first.json");
    let second = dir.path().join("second.json");
    std::fs::write(&broken, "{ não é json").unwrap();
    std::fs::write(
        &login_only,
        r#"{ "opencode": { "type": "oauth", "refresh": "r", "access": "a", "expires": 1 } }"#,
    )
    .unwrap();
    std::fs::write(
        &first,
        r#"{ "opencode": { "type": "api", "key": "do-primeiro" } }"#,
    )
    .unwrap();
    std::fs::write(
        &second,
        r#"{ "opencode": { "type": "api", "key": "do-segundo" } }"#,
    )
    .unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty()).with_opencode_auth_files([
        missing,
        broken,
        login_only,
        first.clone(),
        second,
    ]);

    assert_eq!(
        credentials.resolve(&ProviderId::OpenCodeZen).unwrap(),
        Some(Resolved {
            credential: Credential::api_key("do-primeiro"),
            source: Source::OpenCodeCli(first),
        })
    );
    assert_eq!(credentials.resolve(&ProviderId::OpenCodeGo).unwrap(), None);
}

#[test]
fn the_first_save_creates_the_missing_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("home").join(".trama");
    let credentials = Credentials::new(&folder, MemoryKey::empty());

    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();

    assert!(credentials.path().is_file());
    let mut files: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    // Só o arquivo cifrado e a trava das gravações: nenhum temporário sobra.
    assert_eq!(files, ["credentials.enc", "credentials.lock"]);
}

#[cfg(unix)]
#[test]
fn only_the_owner_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    credentials
        .set(&ProviderId::Anthropic, Credential::api_key("sk-ant-1"))
        .unwrap();

    let mode = std::fs::metadata(credentials.path())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn the_user_credentials_live_in_the_trama_folder_of_the_home() {
    let home = std::env::home_dir().unwrap();

    let user = Credentials::for_user().unwrap();

    assert_eq!(credentials::user_dir(), Some(home.join(".trama")));
    assert_eq!(user.path(), home.join(".trama").join("credentials.enc"));
}

#[test]
fn the_opencode_cli_files_are_looked_up_where_the_cli_keeps_them() {
    let home = std::env::home_dir().unwrap();

    let files = credentials::opencode_cli_auth_files();

    assert_eq!(
        files[..2],
        [
            home.join(".local/share/opencode/auth.json"),
            home.join(".config/opencode/auth.json"),
        ]
    );
}

/// Grava um provider por processo do Trama, os dois ao mesmo tempo na mesma pasta, e devolve o
/// que um terceiro lê depois.
fn two_processes_write_at_once(keys: &MemoryKey) -> Vec<Result<Option<Credential>, String>> {
    let dir = tempfile::tempdir().unwrap();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for (provider, key) in [
            (ProviderId::Anthropic, "sk-ant-a"),
            (ProviderId::OpenAi, "sk-openai-b"),
        ] {
            // Cada processo tem o próprio `Credentials`, sem o lock em memória do outro.
            let process = Credentials::new(dir.path(), keys.clone());
            let start = &start;
            scope.spawn(move || {
                start.wait();
                process.set(&provider, Credential::api_key(key)).unwrap();
            });
        }
    });
    let later = Credentials::new(dir.path(), keys.clone());
    [ProviderId::Anthropic, ProviderId::OpenAi]
        .iter()
        .map(|provider| later.get(provider).map_err(|error| error.to_string()))
        .collect()
}

#[test]
fn two_processes_writing_at_once_keep_both_credentials() {
    for round in 0..40 {
        let keys = MemoryKey::empty();

        let read = two_processes_write_at_once(&keys);

        assert_eq!(
            read,
            [
                Ok(Some(Credential::api_key("sk-ant-a"))),
                Ok(Some(Credential::api_key("sk-openai-b"))),
            ],
            "rodada {round}"
        );
        // A primeira gravação cria a chave; o outro processo usa a mesma.
        assert_eq!(keys.stores(), 1, "rodada {round}");
    }
}

/// Um ambiente com só estas variáveis.
fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + Send + Sync + 'static {
    let vars: HashMap<String, String> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    move |name| vars.get(name).cloned()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}
