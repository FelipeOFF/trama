//! As credenciais e os logins de uma instância pela API do runtime: as chaves guardadas no
//! diretório dela, de onde vem cada credencial e os logins por assinatura contra os emissores
//! falsos dos testes do `trama-llm`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::copilot::{device_code as copilot_device_code, endpoint, poll_error};
use common::login::{
    FAST_POLLING, PendingLogin, chatgpt_access, device_code, free_port, jwt, pending, tokens,
};
use common::{PATIENCE, TestServer};
use serde_json::json;
use tempfile::TempDir;
use trama_runtime::auth::{
    Auth, AuthTarget, CredentialStatus, DeviceCode, Found, LoginKind, PROVIDERS, ProviderId,
    SignIn, login_kind, provider_name,
};
use trama_runtime::{
    CancellationToken, Instance, KeyFile, Options, RuntimeError, Settings, SettingsScope,
};

/// Uma instância num diretório temporário, com a chave de cifra num arquivo e só as variáveis
/// dadas no ambiente.
struct Setup {
    dir: TempDir,
    env: HashMap<String, String>,
}

impl Setup {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            env: HashMap::new(),
        }
    }

    fn with(mut self, name: &str, value: &str) -> Self {
        self.env.insert(name.to_owned(), value.to_owned());
        self
    }

    fn instance(&self) -> Instance {
        Instance::at(self.dir.path().join("instancia"))
    }

    fn key_file(&self) -> PathBuf {
        self.dir.path().join("chave")
    }

    /// A pasta home que o runtime enxerga, vazia até o teste pôr algo nela.
    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn auth(&self) -> Auth {
        let env = self.env.clone();
        let options = Options::default()
            .with_home(self.home())
            .with_key_source(KeyFile::new(self.key_file()))
            .with_env(move |name| env.get(name).cloned());
        Auth::new(self.instance(), &options)
    }
}

fn found(status: &[CredentialStatus], provider: &ProviderId) -> Result<Option<Found>, String> {
    status
        .iter()
        .find(|entry| entry.provider == *provider)
        .unwrap()
        .found
        .clone()
}

#[tokio::test]
async fn status_includes_stored_custom_providers_without_confusing_them_with_builtins() {
    let setup = Setup::new();
    let auth = setup.auth();
    for id in ["zeta", "anthropic"] {
        auth.store_key(&ProviderId::Custom(id.to_owned()), "chave-custom")
            .await
            .unwrap();
    }

    let status = setup.auth().status().await;
    let custom: Vec<_> = status
        .iter()
        .filter(|entry| matches!(entry.provider, ProviderId::Custom(_)))
        .map(|entry| (provider_name(&entry.provider), entry.found.clone()))
        .collect();

    assert_eq!(
        custom,
        [
            ("custom:anthropic".to_owned(), Ok(Some(Found::StoredKey))),
            ("custom:zeta".to_owned(), Ok(Some(Found::StoredKey))),
        ]
    );
    assert_eq!(found(&status, &ProviderId::Anthropic), Ok(None));
}

#[tokio::test]
async fn a_stored_key_lives_in_the_instance_with_the_cipher_key_in_the_key_file() {
    let setup = Setup::new();

    setup
        .auth()
        .store_key(&ProviderId::Anthropic, "  chave-guardada \n")
        .await
        .unwrap();
    let status = setup.auth().status().await;

    let listed: Vec<_> = status.iter().map(|entry| entry.provider.clone()).collect();
    assert_eq!(listed, PROVIDERS);
    assert_eq!(
        found(&status, &ProviderId::Anthropic),
        Ok(Some(Found::StoredKey))
    );
    assert_eq!(found(&status, &ProviderId::OpenAi), Ok(None));
    assert!(setup.instance().dir().join("credentials.enc").is_file());
    let key = std::fs::read_to_string(setup.key_file()).unwrap();
    assert_eq!(key.trim().len(), 64, "{key}");
    assert!(key.trim().chars().all(|c| c.is_ascii_hexdigit()), "{key}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(setup.key_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn the_environment_variable_comes_before_the_stored_key() {
    let setup = Setup::new().with("ANTHROPIC_API_KEY", "chave-do-ambiente");
    let auth = setup.auth();
    auth.store_key(&ProviderId::Anthropic, "chave-guardada")
        .await
        .unwrap();

    let found = auth.credential(&ProviderId::Anthropic).await.unwrap();

    assert_eq!(found, Some(Found::Environment("ANTHROPIC_API_KEY")));
}

#[tokio::test]
async fn the_opencode_key_can_come_from_the_cli_of_opencode_in_the_home_folder() {
    let setup = Setup::new();
    let file = setup.home().join(".local/share/opencode/auth.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        json!({ "opencode": { "type": "api", "key": "oc-1" } }).to_string(),
    )
    .unwrap();

    let found = setup
        .auth()
        .credential(&ProviderId::OpenCodeZen)
        .await
        .unwrap();

    assert_eq!(found, Some(Found::OpenCodeCli(file)));
}

#[tokio::test]
async fn removing_a_credential_says_whether_one_was_stored() {
    let setup = Setup::new();
    let auth = setup.auth();
    auth.store_key(&ProviderId::OpenAi, "chave").await.unwrap();

    let first = auth.remove(&ProviderId::OpenAi).await.unwrap();
    let second = auth.remove(&ProviderId::OpenAi).await.unwrap();

    assert!(first);
    assert!(!second);
    assert_eq!(auth.credential(&ProviderId::OpenAi).await.unwrap(), None);
}

#[tokio::test]
async fn a_key_file_without_a_key_makes_the_stored_credentials_unreadable_with_the_reason() {
    let setup = Setup::new();
    setup
        .auth()
        .store_key(&ProviderId::Anthropic, "chave")
        .await
        .unwrap();
    std::fs::write(setup.key_file(), "não é chave").unwrap();

    let status = setup.auth().status().await;

    let error = found(&status, &ProviderId::Anthropic).unwrap_err();
    assert!(error.contains("64 dígitos hexadecimais"), "{error}");
}

#[test]
fn providers_are_named_as_the_person_types_them() {
    let named: Vec<_> = PROVIDERS.iter().map(provider_name).collect();

    assert_eq!(
        named,
        [
            "anthropic",
            "openai",
            "google",
            "openrouter",
            "opencode",
            "opencode-go",
            "chatgpt",
            "grok",
            "xai",
            "copilot",
            "typesafe"
        ]
    );
    for provider in PROVIDERS {
        assert_eq!(
            AuthTarget::parse(&provider_name(&provider)),
            Some(AuthTarget::Provider(provider))
        );
    }
    assert_eq!(
        AuthTarget::parse("custom:lmstudio"),
        Some(AuthTarget::Provider(ProviderId::Custom(
            "lmstudio".to_owned()
        )))
    );
    assert_eq!(
        provider_name(&ProviderId::Custom("lmstudio".to_owned())),
        "custom:lmstudio"
    );
    assert_eq!(
        AuthTarget::parse("claude-agent"),
        Some(AuthTarget::ClaudeAgent)
    );
    assert_eq!(AuthTarget::parse("custom:"), None);
    assert_eq!(AuthTarget::parse("Anthropic"), None);
    assert_eq!(login_kind(&ProviderId::ChatGpt), LoginKind::Browser);
    assert_eq!(login_kind(&ProviderId::Grok), LoginKind::DeviceCode);
    assert_eq!(login_kind(&ProviderId::Copilot), LoginKind::DeviceCode);
    assert_eq!(login_kind(&ProviderId::Anthropic), LoginKind::ApiKey);
}

#[tokio::test]
async fn the_chatgpt_login_keeps_the_tokens_in_the_instance() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-42"), Some("rt-1"), Some(3600)));
    let setup = Setup::new();
    let login = setup
        .auth()
        .chatgpt()
        .with_issuer(issuer.base_url())
        .with_callback_ports([free_port()]);

    let pending = PendingLogin::start(&login).await;
    let state = pending.param("state");
    pending
        .redirect(&[("code", "code-1"), ("state", &state)])
        .await;
    let signed_in = pending.finish().await.unwrap();

    assert_eq!(
        signed_in,
        SignIn::SignedIn {
            account_id: Some("acct-42".to_owned())
        }
    );
    assert_eq!(
        setup.auth().credential(&ProviderId::ChatGpt).await.unwrap(),
        Some(Found::StoredLogin {
            account: Some("acct-42".to_owned())
        })
    );
}

#[tokio::test]
async fn the_grok_login_shows_the_code_and_keeps_the_tokens_in_the_instance() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(pending());
    issuer.reply(tokens(
        &jwt(json!({ "sub": "user-1" })),
        Some("rt-grok"),
        Some(3600),
    ));
    let setup = Setup::new();
    let login = setup
        .auth()
        .grok()
        .with_issuer(issuer.base_url())
        .with_polling(FAST_POLLING);

    let shown = Arc::new(Mutex::new(None));
    let seen = shown.clone();
    let signed_in = tokio::time::timeout(
        PATIENCE,
        login.sign_in(
            move |code: &DeviceCode| *seen.lock().unwrap() = Some(code.user_code.clone()),
            CancellationToken::new(),
        ),
    )
    .await
    .expect("o login não terminou a tempo")
    .unwrap();

    assert_eq!(signed_in, SignIn::SignedIn { account_id: None });
    assert_eq!(shown.lock().unwrap().as_deref(), Some("ABCD-1234"));
    assert_eq!(
        setup.auth().credential(&ProviderId::Grok).await.unwrap(),
        Some(Found::StoredLogin { account: None })
    );
}

#[tokio::test]
async fn the_copilot_login_keeps_the_tokens_and_the_endpoint_in_the_instance() {
    let github = TestServer::start().await;
    let api = TestServer::start().await;
    github.reply(copilot_device_code(&github, 0));
    github.reply(poll_error("authorization_pending"));
    github.reply(common::copilot::tokens(
        "ghu_acesso",
        "ghr_renovacao",
        28_800,
    ));
    api.reply(endpoint("https://api.individual.githubcopilot.com"));
    let setup = Setup::new();
    setup.settings(&json!({ "providers": { "copilot": {
        "github_url": github.base_url(),
        "github_api_url": api.base_url(),
    } } }));
    let login = setup.auth().copilot().with_polling(FAST_POLLING);
    // Keep this test local even if setting resolution regresses.
    for server in [&github, &api] {
        assert!(format!("{login:?}").contains(&server.base_url()));
    }

    let signed_in = tokio::time::timeout(
        PATIENCE,
        login.sign_in(|_: &DeviceCode| {}, CancellationToken::new()),
    )
    .await
    .expect("o login não terminou a tempo")
    .unwrap();

    assert_eq!(signed_in, SignIn::SignedIn { account_id: None });
    assert_eq!(api.requests()[0].path, "/graphql");
    assert_eq!(
        setup.auth().credential(&ProviderId::Copilot).await.unwrap(),
        Some(Found::StoredLogin { account: None })
    );
}

#[test]
fn the_copilot_urls_have_independent_environment_overrides() {
    let setup = Setup::new().with("TRAMA_GITHUB_API_URL", "https://api.git.example");
    setup.settings(&json!({ "providers": { "copilot": {
        "github_url": "https://git.example",
        "github_api_url": "https://api.old.example",
    } } }));

    let login = format!("{:?}", setup.auth().copilot());

    assert!(login.contains("https://git.example"), "{login}");
    assert!(login.contains("https://api.git.example"), "{login}");
    assert!(!login.contains("https://api.old.example"), "{login}");
}

#[test]
fn a_copilot_login_uses_the_api_host_of_github_enterprise() {
    let setup = Setup::new();
    setup.settings(&json!({ "providers": { "copilot": {
        "github_url": "https://company.ghe.com",
    } } }));

    let login = format!("{:?}", setup.auth().copilot());

    assert!(login.contains("https://api.company.ghe.com"), "{login}");
}

#[tokio::test]
async fn without_an_installation_the_claude_agent_is_not_started() {
    let setup = Setup::new();

    let agent = setup.auth().claude_agent(false).await.unwrap();

    assert!(agent.is_none());
    assert!(!setup.instance().agents().exists());
}

#[tokio::test]
async fn a_relative_claude_agent_executable_is_refused() {
    let setup = Setup::new().with("TRAMA_CLAUDE_ACP_EXECUTABLE", "claude-agent-acp");

    let refused = setup.auth().claude_agent(false).await.unwrap_err();

    assert!(
        matches!(refused, RuntimeError::AgentExecutable(_)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_debug_of_auth_leaves_the_environment_and_the_key_file_out() {
    let setup = Setup::new().with("ANTHROPIC_API_KEY", "segredo-do-ambiente");

    let shown = format!("{:?}", setup.auth());

    assert!(!shown.contains("segredo"), "{shown}");
    assert!(
        !shown.contains(&setup.key_file().display().to_string()),
        "{shown}"
    );
    assert!(shown.contains("KeyFile(..)"), "{shown}");
}

#[tokio::test]
async fn a_key_file_that_cannot_be_read_makes_the_stored_credentials_unreadable() {
    let setup = Setup::new();
    setup
        .auth()
        .store_key(&ProviderId::Anthropic, "chave")
        .await
        .unwrap();
    std::fs::remove_file(setup.key_file()).unwrap();
    std::fs::create_dir(setup.key_file()).unwrap();

    let status = setup.auth().status().await;

    let error = found(&status, &ProviderId::Anthropic).unwrap_err();
    assert!(error.contains("não pôde ser usada"), "{error}");
}

impl Setup {
    /// Writes the instance's settings file.
    fn settings(&self, settings: &serde_json::Value) {
        let file = self.instance().settings();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, settings.to_string()).unwrap();
    }
}

#[tokio::test]
async fn the_chatgpt_login_takes_the_issuer_and_the_callback_port_from_the_settings() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-7"), Some("rt-1"), Some(3600)));
    let setup = Setup::new();
    let port = free_port();
    setup.settings(&json!({ "providers": { "chatgpt": {
        "issuer": issuer.base_url(),
        "callback_port": port,
    } } }));

    let pending = PendingLogin::start(&setup.auth().chatgpt()).await;

    assert!(
        pending
            .authorize
            .as_str()
            .starts_with(&format!("{}/oauth/authorize", issuer.base_url())),
        "{}",
        pending.authorize
    );
    assert_eq!(pending.callback_port(), port);
    let state = pending.param("state");
    pending
        .redirect(&[("code", "code-1"), ("state", &state)])
        .await;
    assert_eq!(
        pending.finish().await.unwrap(),
        SignIn::SignedIn {
            account_id: Some("acct-7".to_owned())
        }
    );
    assert_eq!(issuer.requests()[0].path, "/oauth/token");
}

#[tokio::test]
async fn the_chatgpt_environment_passes_ahead_of_the_settings() {
    let issuer = TestServer::start().await;
    let port = free_port();
    let setup = Setup::new()
        .with("TRAMA_CHATGPT_ISSUER", &issuer.base_url())
        .with("TRAMA_CHATGPT_CALLBACK_PORT", &port.to_string());
    setup.settings(&json!({ "providers": { "chatgpt": {
        "issuer": "http://127.0.0.1:9/not-this-one",
        "callback_port": 9,
    } } }));

    let pending = PendingLogin::start(&setup.auth().chatgpt()).await;

    assert!(
        pending.authorize.as_str().starts_with(&issuer.base_url()),
        "{}",
        pending.authorize
    );
    assert_eq!(pending.callback_port(), port);
}

#[tokio::test]
async fn a_zero_port_in_the_environment_uses_the_configured_chatgpt_port() {
    let setup = Setup::new().with("TRAMA_CHATGPT_CALLBACK_PORT", "0");
    let port = free_port();
    setup.settings(&json!({ "providers": { "chatgpt": { "callback_port": port } } }));

    let pending = PendingLogin::start(&setup.auth().chatgpt()).await;

    assert_eq!(pending.callback_port(), port);
}

#[test]
fn the_chatgpt_callback_port_belongs_to_the_instance() {
    let setup = Setup::new();
    setup.settings(&json!({ "providers": { "chatgpt": { "callback_port": 1555 } } }));
    let file = setup.instance().settings();

    assert!(
        Settings::check_file(&file, SettingsScope::Instance)
            .unwrap()
            .is_empty()
    );
    let errors = Settings::check_file(&file, SettingsScope::Workspace).unwrap();
    assert!(
        matches!(errors.as_slice(), [trama_runtime::SettingsError::Invalid { key, .. }]
        if key == "providers.chatgpt.callback_port"),
        "{errors:?}"
    );
}

#[tokio::test]
async fn the_grok_login_takes_the_issuer_from_the_settings() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("WXYZ-0000", 600, Some(0)));
    issuer.reply(tokens(
        &jwt(json!({ "sub": "user-2" })),
        Some("rt-grok"),
        Some(3600),
    ));
    let setup = Setup::new();
    setup.settings(&json!({ "providers": { "grok": { "issuer": issuer.base_url() } } }));
    let login = setup.auth().grok().with_polling(FAST_POLLING);

    let signed_in = tokio::time::timeout(
        PATIENCE,
        login.sign_in(|_: &DeviceCode| {}, CancellationToken::new()),
    )
    .await
    .expect("the login did not end in time")
    .unwrap();

    assert_eq!(signed_in, SignIn::SignedIn { account_id: None });
    let paths: Vec<String> = issuer
        .requests()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(paths, ["/oauth2/device/code", "/oauth2/token"]);
}

#[tokio::test]
async fn a_broken_settings_file_leaves_the_login_on_its_defaults() {
    let setup = Setup::new();
    let file = setup.instance().settings();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{ not json").unwrap();

    let login = setup.auth().chatgpt();

    assert!(
        format!("{login:?}").contains("https://auth.openai.com"),
        "{login:?}"
    );
}
