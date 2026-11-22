//! O cofre de segredos pela API do runtime (I51, I54 a I57): os valores e as referências `op://`
//! cifrados ao lado das credenciais, as opções em `secrets.<NOME>` nas settings da instância, o
//! `.env` importado e o `op` do 1Password, sempre um falso no `PATH` do teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::MemoryKey;
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::WorkspaceId;
use trama_llm::credentials::{CredentialError, Credentials, ProviderId};
use trama_runtime::secrets::{Kept, SecretError, SecretName, SecretOptions, Secrets, Source};
use trama_runtime::{Instance, Options};

/// Uma instância temporária com a chave na memória do teste, uma pasta home e uma pasta `bin`,
/// o único `PATH` que o cofre enxerga.
struct Vault {
    dir: TempDir,
    keys: MemoryKey,
    env: HashMap<&'static str, String>,
}

impl Vault {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        let env = HashMap::from([("PATH", dir.path().join("bin").display().to_string())]);
        Self {
            dir,
            keys: MemoryKey::empty(),
            env,
        }
    }

    fn instance(&self) -> PathBuf {
        self.dir.path().join("instancia")
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// O cofre da instância, como o de uma sessão nova do Trama.
    fn secrets(&self) -> Secrets {
        let env = self.env.clone();
        let options = Options::default()
            .with_key_source(self.keys.clone())
            .with_home(self.home())
            .with_env(move |name| env.get(name).cloned());
        Secrets::new(Instance::at(self.instance()), &options)
    }

    fn settings(&self, settings: &Value) {
        fs::create_dir_all(self.instance()).unwrap();
        fs::write(self.instance().join("settings.json"), settings.to_string()).unwrap();
    }

    /// Um `op` falso na pasta `bin`: grava os argumentos em `args` e responde à referência
    /// `op://Dev/GitHub/token`; as do cofre `Erros` saem vazias, sem texto, sem UTF-8 ou mortas
    /// por sinal, e as outras falham como um item que não existe.
    fn fake_op(&self) {
        let bin = self.dir.path().join("bin");
        let script = bin.join("op");
        fs::write(
            &script,
            "#!/bin/sh\n\
             printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n\
             case \"$3\" in\n\
               op://Dev/GitHub/token) printf 'ghp_do_1password_123' ;;\n\
               op://Erros/Vazio/token) ;;\n\
               op://Erros/Calado/token) exit 3 ;;\n\
               op://Erros/Binario/token) printf '\\377\\376' ;;\n\
               op://Erros/Sinal/token) kill -9 $$ ;;\n\
               *) echo \"[ERROR] \\\"$3\\\" isn't an item.\" >&2; exit 1 ;;\n\
             esac\n",
        )
        .unwrap();
        make_executable(&script);
    }

    /// Os argumentos que o `op` falso recebeu.
    fn op_args(&self) -> String {
        fs::read_to_string(self.dir.path().join("bin").join("args")).unwrap()
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn name(text: &str) -> SecretName {
    text.parse().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_is_kept_encrypted_beside_the_credentials_and_read_by_the_next_session() {
    let vault = Vault::new();

    let kept = vault
        .secrets()
        .set(&name("GITHUB_TOKEN"), "  ghp_guardado_42 \n")
        .await
        .unwrap();

    assert_eq!(kept, Kept::Value);
    assert_eq!(
        vault
            .secrets()
            .resolve(&name("GITHUB_TOKEN"))
            .await
            .unwrap()
            .as_deref(),
        Some("ghp_guardado_42")
    );
    assert_eq!(vault.secrets().resolve(&name("OUTRO")).await.unwrap(), None);
    let file = vault.instance().join("secrets.enc");
    let bytes = fs::read(&file).unwrap();
    assert!(
        !bytes
            .windows(b"ghp_guardado_42".len())
            .any(|window| window == b"ghp_guardado_42")
    );
    assert!(
        !bytes
            .windows(b"GITHUB_TOKEN".len())
            .any(|window| window == b"GITHUB_TOKEN")
    );
    assert_eq!(vault.keys.stores(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_vault_and_the_credentials_share_the_key_and_keep_each_other() {
    let vault = Vault::new();
    let credentials = Credentials::new(vault.instance(), vault.keys.clone());
    credentials
        .set(
            &ProviderId::Anthropic,
            trama_llm::credentials::Credential::api_key("sk-ant-1"),
        )
        .unwrap();

    vault
        .secrets()
        .set(&name("TOKEN"), "valor-do-token")
        .await
        .unwrap();
    credentials
        .set(
            &ProviderId::OpenAi,
            trama_llm::credentials::Credential::api_key("sk-openai-2"),
        )
        .unwrap();

    assert_eq!(vault.keys.stores(), 1);
    assert!(credentials.get(&ProviderId::Anthropic).unwrap().is_some());
    assert_eq!(
        vault
            .secrets()
            .resolve(&name("TOKEN"))
            .await
            .unwrap()
            .as_deref(),
        Some("valor-do-token")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_does_not_open_keeps_the_secrets_and_says_why() {
    let vault = Vault::new();
    vault
        .secrets()
        .set(&name("TOKEN"), "valor-do-token")
        .await
        .unwrap();
    let file = vault.instance().join("secrets.enc");

    vault.keys.forget();
    let missing = vault.secrets().resolve(&name("TOKEN")).await.unwrap_err();
    vault.keys.fail_with("o keychain está trancado");
    let refused = vault.secrets().list().await.unwrap_err();
    let other = Vault::new();
    fs::create_dir_all(other.instance()).unwrap();
    fs::copy(&file, other.instance().join("secrets.enc")).unwrap();
    other
        .secrets()
        .set(&name("OUTRO"), "outro-valor")
        .await
        .unwrap_err();
    Credentials::new(other.instance(), other.keys.clone())
        .set(
            &ProviderId::Anthropic,
            trama_llm::credentials::Credential::api_key("sk-ant-1"),
        )
        .unwrap();
    let undecryptable = other.secrets().resolve(&name("TOKEN")).await.unwrap_err();
    let mut newer = fs::read(&file).unwrap();
    newer[0] = 9;
    fs::write(&file, newer).unwrap();
    let unsupported = Vault {
        keys: MemoryKey::with([1; 32]),
        ..Vault::new()
    };
    fs::create_dir_all(unsupported.instance()).unwrap();
    fs::copy(&file, unsupported.instance().join("secrets.enc")).unwrap();
    let unsupported = unsupported.secrets().list().await.unwrap_err();

    assert!(
        matches!(
            missing,
            SecretError::Credentials(CredentialError::MissingKey { .. })
        ),
        "{missing:?}"
    );
    assert!(refused.to_string().contains("o keychain está trancado"));
    assert!(
        undecryptable.to_string().contains("os segredos de"),
        "{undecryptable}"
    );
    assert!(undecryptable.to_string().contains("não decifram"));
    assert!(
        unsupported
            .to_string()
            .contains("o arquivo do cofre de segredos"),
        "{unsupported}"
    );
    assert!(
        unsupported.to_string().contains("formato 9"),
        "{unsupported}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_shows_names_options_and_pending_secrets_without_values() {
    let mut vault = Vault::new();
    vault
        .env
        .insert("DO_AMBIENTE", "valor-do-ambiente".to_owned());
    vault.settings(&json!({
        "secrets": {
            "GITHUB_TOKEN": { "description": "Token do GitHub" },
            "PENDENTE": {
                "description": "Ainda sem valor",
                "redact": false,
                "workspaces": ["~/projeto"]
            },
            "DO_AMBIENTE": {}
        }
    }));
    let secrets = vault.secrets();
    secrets
        .set(&name("GITHUB_TOKEN"), "ghp_valor_123")
        .await
        .unwrap();
    secrets
        .set(&name("SEM_OPCOES"), "op://Dev/GitHub/token")
        .await
        .unwrap();

    let entries = secrets.list().await.unwrap();

    let summary: Vec<_> = entries
        .iter()
        .map(|entry| {
            (
                entry.name.as_str(),
                entry.declared,
                entry.kept.clone(),
                entry.is_pending(),
                entry.in_environment,
                entry.options.description.as_deref(),
                entry.options.redact,
                entry.options.workspaces.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("DO_AMBIENTE", true, None, true, true, None, true, vec![]),
            (
                "GITHUB_TOKEN",
                true,
                Some(Kept::Value),
                false,
                false,
                Some("Token do GitHub"),
                true,
                vec![]
            ),
            (
                "PENDENTE",
                true,
                None,
                true,
                false,
                Some("Ainda sem valor"),
                false,
                vec!["~/projeto".to_owned()]
            ),
            (
                "SEM_OPCOES",
                false,
                Some(Kept::Reference("op://Dev/GitHub/token".to_owned())),
                false,
                false,
                None,
                true,
                vec![]
            ),
        ]
    );
    assert!(!format!("{entries:?}").contains("ghp_valor_123"));
    assert_eq!(secrets.home(), Some(vault.home().as_path()));
    assert_eq!(
        secrets.options(&name("PENDENTE")).await.unwrap().workspaces,
        ["~/projeto"]
    );
    assert_eq!(
        secrets.options(&name("NENHUM")).await.unwrap(),
        SecretOptions::default()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_name_that_is_not_a_secret_name_points_to_the_settings_key() {
    let vault = Vault::new();
    vault.settings(&json!({ "secrets": { "meu-token": {} } }));

    let error = vault.secrets().list().await.unwrap_err();

    assert!(error.is_usage(), "{error:?}");
    assert!(error.to_string().contains("`secrets.meu-token`"), "{error}");
    assert!(
        error
            .to_string()
            .contains(&vault.instance().join("settings.json").display().to_string()),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_secret_leaves_its_options_and_makes_it_pending() {
    let vault = Vault::new();
    let secrets = vault.secrets();
    assert!(!secrets.remove(&name("TOKEN")).await.unwrap());
    assert!(!vault.instance().exists());
    vault.settings(&json!({ "secrets": { "TOKEN": { "description": "x" } } }));
    secrets.set(&name("TOKEN"), "valor-do-token").await.unwrap();

    assert!(secrets.remove(&name("TOKEN")).await.unwrap());

    assert!(!secrets.remove(&name("TOKEN")).await.unwrap());
    assert_eq!(secrets.resolve(&name("TOKEN")).await.unwrap(), None);
    let entries = secrets.list().await.unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].is_pending());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_value_and_a_broken_reference_are_refused_without_storing() {
    let vault = Vault::new();
    let secrets = vault.secrets();

    let empty = secrets.set(&name("TOKEN"), " \n").await.unwrap_err();
    let broken = secrets
        .set(&name("TOKEN"), "op://Dev/item")
        .await
        .unwrap_err();
    let blank = secrets
        .set(&name("TOKEN"), "op://Dev/ /campo")
        .await
        .unwrap_err();

    assert!(empty.is_usage() && broken.is_usage() && blank.is_usage());
    assert!(empty.to_string().contains("TOKEN está vazio"), "{empty}");
    assert!(
        broken.to_string().contains("op://cofre/item/campo"),
        "{broken}"
    );
    assert!(!vault.instance().join("secrets.enc").exists());
    assert!(secrets.list().await.unwrap().is_empty());
}

#[test]
fn a_secret_name_has_letters_digits_and_underscores_starting_with_a_letter_or_underscore() {
    for valid in ["TOKEN", "_x", "a1_B2"] {
        assert_eq!(valid.parse::<SecretName>().unwrap().to_string(), valid);
    }
    for invalid in ["", "1TOKEN", "meu-token", "token.x", "çã"] {
        let error = invalid.parse::<SecretName>().unwrap_err();
        assert!(
            error.to_string().contains(&format!("`{invalid}`")),
            "{error}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_op_reference_is_resolved_by_op_read_when_used() {
    let vault = Vault::new();
    vault.fake_op();
    let secrets = vault.secrets();

    let kept = secrets
        .set(&name("GITHUB_TOKEN"), "op://Dev/GitHub/token")
        .await
        .unwrap();
    let found = secrets
        .lookup(&name("GITHUB_TOKEN"))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(kept, Kept::Reference("op://Dev/GitHub/token".to_owned()));
    assert_eq!(found.value, "ghp_do_1password_123");
    assert_eq!(found.source, Source::OnePassword);
    assert_eq!(
        vault.op_args(),
        "read\n--no-newline\nop://Dev/GitHub/token\n"
    );
    assert!(!format!("{found:?}").contains("ghp_do_1password_123"));
    assert_eq!(
        secrets
            .resolve(&name("GITHUB_TOKEN"))
            .await
            .unwrap()
            .as_deref(),
        Some("ghp_do_1password_123")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_op_or_with_op_failing_the_error_says_what_to_do() {
    let vault = Vault::new();
    let secrets = vault.secrets();
    secrets
        .set(&name("SEM_OP"), "op://Dev/GitHub/token")
        .await
        .unwrap();
    let missing = secrets.resolve(&name("SEM_OP")).await.unwrap_err();
    vault.fake_op();
    secrets
        .set(&name("OUTRO"), "op://Dev/Outro/token?attribute=otp")
        .await
        .unwrap();
    for (each, item) in [
        ("VAZIO", "Vazio"),
        ("CALADO", "Calado"),
        ("BINARIO", "Binario"),
        ("SINAL", "Sinal"),
    ] {
        let reference = format!("op://Erros/{item}/token");
        secrets.set(&name(each), &reference).await.unwrap();
    }

    let failed = secrets.resolve(&name("OUTRO")).await.unwrap_err();
    let empty = secrets.resolve(&name("VAZIO")).await.unwrap_err();
    let quiet = secrets.resolve(&name("CALADO")).await.unwrap_err();
    let binary = secrets.resolve(&name("BINARIO")).await.unwrap_err();
    let killed = secrets.resolve(&name("SINAL")).await.unwrap_err();
    fs::write(vault.dir.path().join("bin").join("op"), "#!/nao/existe\n").unwrap();
    let broken = secrets.resolve(&name("OUTRO")).await.unwrap_err();

    assert!(
        matches!(missing, SecretError::OpMissing { .. }),
        "{missing:?}"
    );
    assert!(
        missing.to_string().contains("`op` não está no PATH"),
        "{missing}"
    );
    assert!(
        missing.to_string().contains("trama secret set SEM_OP"),
        "{missing}"
    );
    assert!(!missing.is_usage());
    assert!(
        failed
            .to_string()
            .contains("o `op read` do segredo OUTRO falhou")
    );
    assert!(failed.to_string().contains("saiu com 1"), "{failed}");
    assert!(
        failed
            .to_string()
            .contains("\"op://Dev/Outro/token?attribute=otp\" isn't an item"),
        "{failed}"
    );
    assert!(empty.to_string().contains("o valor está vazio"), "{empty}");
    assert!(quiet.to_string().ends_with("falhou: saiu com 3"), "{quiet}");
    assert!(binary.to_string().contains("não é texto UTF-8"), "{binary}");
    assert!(killed.to_string().contains("foi interrompido"), "{killed}");
    assert!(broken.to_string().contains("o `op` não rodou"), "{broken}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_environment_goes_before_the_vault() {
    let mut vault = Vault::new();
    vault.env.insert("TOKEN", "valor-do-ambiente".to_owned());
    vault.env.insert("VAZIO", String::new());
    let secrets = vault.secrets();
    secrets.set(&name("TOKEN"), "valor-do-cofre").await.unwrap();
    secrets.set(&name("VAZIO"), "valor-guardado").await.unwrap();

    let token = secrets.lookup(&name("TOKEN")).await.unwrap().unwrap();
    let empty = secrets.lookup(&name("VAZIO")).await.unwrap().unwrap();
    let path = secrets.lookup(&name("PATH")).await.unwrap().unwrap();
    let none = secrets.lookup(&name("NADA")).await.unwrap();

    assert_eq!(
        (token.value.as_str(), token.source),
        ("valor-do-ambiente", Source::Environment)
    );
    assert_eq!(
        (empty.value.as_str(), empty.source),
        ("valor-guardado", Source::Vault)
    );
    assert_eq!(path.source, Source::Environment);
    assert_eq!(none, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_env_file_is_imported_in_one_write_and_its_empty_variables_are_left_out() {
    let vault = Vault::new();
    let file = vault.dir.path().join(".env");
    fs::write(
        &file,
        "\u{feff}# credenciais do projeto\n\
         GITHUB_TOKEN=ghp_importado_1\n\
         export NPM_TOKEN = 'npm literal \\n # sem comentário'  # comentário\n\
         SENHA=\"linha 1\\nlinha 2 \\\"aspas\\\" \\\\ \\x\"\n\
         CHAVE='-----BEGIN-----\n\
         abc\n\
         -----END-----'\n\
         \n\
         URL=https://exemplo.com/#ancora # comentário\r\n\
         VAZIA=\n\
         COMENTADA= # só comentário\n\
         OP=op://Dev/GitHub/token\n\
         GITHUB_TOKEN=ghp_importado_2\n",
    )
    .unwrap();
    let secrets = vault.secrets();

    let imported = secrets.import(&file).await.unwrap();

    let kept: Vec<_> = imported
        .kept
        .iter()
        .map(|(name, kept)| (name.as_str(), kept.clone()))
        .collect();
    assert_eq!(
        kept,
        [
            ("GITHUB_TOKEN", Kept::Value),
            ("NPM_TOKEN", Kept::Value),
            ("SENHA", Kept::Value),
            ("CHAVE", Kept::Value),
            ("URL", Kept::Value),
            ("OP", Kept::Reference("op://Dev/GitHub/token".to_owned())),
            ("GITHUB_TOKEN", Kept::Value),
        ]
    );
    let empty: Vec<_> = imported.empty.iter().map(SecretName::as_str).collect();
    assert_eq!(empty, ["VAZIA", "COMENTADA"]);
    for (secret, value) in [
        ("GITHUB_TOKEN", "ghp_importado_2"),
        ("NPM_TOKEN", "npm literal \\n # sem comentário"),
        ("SENHA", "linha 1\nlinha 2 \"aspas\" \\ \\x"),
        ("CHAVE", "-----BEGIN-----\nabc\n-----END-----"),
        ("URL", "https://exemplo.com/#ancora"),
    ] {
        assert_eq!(
            secrets.resolve(&name(secret)).await.unwrap().as_deref(),
            Some(value),
            "{secret}"
        );
    }
    assert_eq!(vault.keys.stores(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_env_file_with_a_line_that_does_not_hold_stores_nothing_and_points_to_the_line() {
    let vault = Vault::new();
    let secrets = vault.secrets();

    for (text, line, message) in [
        ("A=1\nSEM_IGUAL\n", 2, "falta o `=`"),
        ("A=1\n\n1A=2\n", 3, "o nome `1A` não vale"),
        ("A=\"aberta\nB=2\n", 1, "a aspa \" aberta não fecha"),
        ("A='aberta\n", 1, "a aspa ' aberta não fecha"),
        ("A=\"x\" sobra\n", 1, "sobra texto depois da aspa"),
        ("A=\"x\\", 1, "a aspa \" aberta não fecha"),
        ("A=op://Dev\n", 0, "op://cofre/item/campo"),
    ] {
        let file = vault.dir.path().join(".env");
        fs::write(&file, text).unwrap();

        let error = secrets.import(&file).await.unwrap_err();

        assert!(error.is_usage(), "{error:?}");
        if line > 0 {
            assert!(
                error.to_string().contains(&format!("a linha {line} de")),
                "{text:?}: {error}"
            );
        }
        assert!(error.to_string().contains(message), "{text:?}: {error}");
    }
    let missing = secrets
        .import(&vault.dir.path().join("nada.env"))
        .await
        .unwrap_err();
    let only_comments = vault.dir.path().join("comentarios.env");
    fs::write(&only_comments, "# nada\nVAZIA=\n").unwrap();
    let nothing = secrets.import(&only_comments).await.unwrap();

    assert!(!missing.is_usage());
    assert!(missing.to_string().contains("nada.env"), "{missing}");
    assert!(nothing.kept.is_empty());
    assert!(!vault.instance().join("secrets.enc").exists());
}

#[test]
fn a_secret_is_released_for_a_workspace_by_its_id_or_its_root() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let root = home.join("projeto");
    fs::create_dir_all(&root).unwrap();
    let workspace = WorkspaceId::new();
    let released = |entries: &[String], home: Option<&Path>| {
        let options: SecretOptions =
            serde_json::from_value(json!({ "workspaces": entries })).unwrap();
        options.released_for(workspace, &root, home)
    };

    assert!(released(&[workspace.to_string()], None));
    assert!(released(&["~/projeto".to_owned()], Some(&home)));
    assert!(released(&["~".to_owned()], Some(&root)));
    assert!(released(&[root.display().to_string()], None));
    assert!(released(
        &[home.join("projeto/../projeto").display().to_string()],
        None
    ));
    assert!(!released(&["~/projeto".to_owned()], None));
    assert!(!released(&["projeto".to_owned()], Some(&home)));
    assert!(!released(&[WorkspaceId::new().to_string()], Some(&home)));
    assert!(!released(&[], Some(&home)));
}
