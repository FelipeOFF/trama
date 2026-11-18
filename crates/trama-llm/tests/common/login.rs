//! Os emissores dos logins por assinatura no servidor local de teste, o navegador simulado e o
//! que fica guardado nas credenciais.

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use trama_core::Timestamp;
use trama_llm::CancellationToken;

use trama_llm::chatgpt::ChatGptLogin;
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_llm::grok::GrokLogin;
use trama_llm::login::{DevicePolling, LoginError, SignIn};
use url::Url;

use super::{MemoryKey, PATIENCE, Reply, TestServer};

/// Uma porta de `127.0.0.1` que estava livre agora há pouco.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// As credenciais numa pasta temporária, com a chave de cifra em memória. A pasta vive enquanto
/// o valor devolvido viver.
pub fn credentials() -> (tempfile::TempDir, Arc<Credentials>) {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Arc::new(Credentials::new(dir.path(), MemoryKey::empty()));
    (dir, credentials)
}

/// O login do `ChatGPT` com o emissor no servidor de teste e o callback em duas portas livres.
pub fn chatgpt_login(issuer: &TestServer, credentials: &Arc<Credentials>) -> ChatGptLogin {
    ChatGptLogin::new(credentials.clone())
        .with_issuer(issuer.base_url())
        .with_callback_ports([free_port(), free_port()])
}

/// As esperas curtas do device flow nos testes: o `slow_down` soma 100 ms.
pub const FAST_POLLING: DevicePolling = DevicePolling {
    default_interval: Duration::from_millis(10),
    minimum_interval: Duration::ZERO,
    slow_down_step: Duration::from_millis(100),
};

/// O login do Grok com o emissor no servidor de teste e as esperas curtas.
pub fn grok_login(issuer: &TestServer, credentials: &Arc<Credentials>) -> GrokLogin {
    GrokLogin::new(credentials.clone())
        .with_issuer(issuer.base_url())
        .with_polling(FAST_POLLING)
}

/// A autorização de dispositivo do emissor: o código vale `expires_in` segundos.
pub fn device_code(user_code: &str, expires_in: u64, interval: Option<u64>) -> Reply {
    let mut body = json!({
        "device_code": "dc-1",
        "user_code": user_code,
        "verification_uri": "https://accounts.x.ai/device",
        "verification_uri_complete": format!("https://accounts.x.ai/device?user_code={user_code}"),
        "expires_in": expires_in
    });
    if let Some(interval) = interval {
        body["interval"] = json!(interval);
    }
    Reply::json(200, body)
}

/// A resposta do polling enquanto a pessoa não autorizou.
pub fn pending() -> Reply {
    oauth_error(
        400,
        "authorization_pending",
        "The user has not yet authorized",
    )
}

/// Um JWT sem assinatura de verdade, com estas claims: o Trama só lê o que vem dentro.
pub fn jwt(claims: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("{header}.{payload}.assinatura")
}

/// O access token do `ChatGPT`, com a conta na claim da `OpenAI`.
pub fn chatgpt_access(account: &str) -> String {
    jwt(json!({
        "https://api.openai.com/auth": { "chatgpt_account_id": account, "chatgpt_plan_type": "plus" },
        "sub": "user-1"
    }))
}

/// A resposta do emissor com os tokens.
pub fn tokens(access: &str, refresh: Option<&str>, expires_in: Option<u64>) -> Reply {
    let mut body = json!({ "access_token": access, "token_type": "Bearer" });
    if let Some(refresh) = refresh {
        body["refresh_token"] = json!(refresh);
    }
    if let Some(expires_in) = expires_in {
        body["expires_in"] = json!(expires_in);
    }
    Reply::json(200, body)
}

/// Um erro OAuth do emissor (RFC 6749, 5.2).
pub fn oauth_error(status: u16, error: &str, description: &str) -> Reply {
    Reply::json(
        status,
        json!({ "error": error, "error_description": description }),
    )
}

/// Os tokens guardados do provider; falha se não houver um login guardado.
pub fn stored(credentials: &Credentials, provider: &ProviderId) -> OAuthTokens {
    match credentials.get(provider).unwrap() {
        Some(Credential::OAuth(tokens)) => tokens,
        other => panic!("esperava um login guardado para {provider}, veio {other:?}"),
    }
}

/// Guarda um login do provider com o access token que expira daqui a `expires_in` segundos.
pub fn signed_in(
    credentials: &Credentials,
    provider: &ProviderId,
    access: &str,
    expires_in: i64,
    account: Option<&str>,
) {
    let tokens = OAuthTokens::new("rt-guardado").with_access(access, Some(in_seconds(expires_in)));
    let tokens = match account {
        Some(account) => tokens.with_account(account),
        None => tokens,
    };
    credentials
        .set(provider, Credential::OAuth(tokens))
        .unwrap();
}

/// O instante daqui a `seconds` segundos, pelo relógio do sistema.
pub fn in_seconds(seconds: i64) -> Timestamp {
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    Timestamp::from_millis(now + seconds * 1000)
}

/// Um login do `ChatGPT` em andamento, com a página de autorização que o "navegador" abriu.
#[derive(Debug)]
pub struct PendingLogin {
    pub authorize: Url,
    task: JoinHandle<Result<SignIn, LoginError>>,
}

impl PendingLogin {
    /// Começa o login e espera o navegador abrir.
    pub async fn start(login: &ChatGptLogin) -> Self {
        Self::start_with(login, CancellationToken::new()).await
    }

    /// Como [`PendingLogin::start`], com o cancelamento dado.
    pub async fn start_with(login: &ChatGptLogin, cancel: CancellationToken) -> Self {
        let (opened, url) = oneshot::channel();
        let login = login.clone();
        let task = tokio::spawn(async move {
            login
                .sign_in(
                    move |url: &str| {
                        let _ = opened.send(url.to_owned());
                    },
                    cancel,
                )
                .await
        });
        let url = tokio::time::timeout(PATIENCE, url)
            .await
            .expect("o login não abriu o navegador a tempo")
            .expect("o login terminou sem abrir o navegador");
        Self {
            authorize: Url::parse(&url).unwrap(),
            task,
        }
    }

    /// Os parâmetros da página de autorização.
    pub fn params(&self) -> BTreeMap<String, String> {
        self.authorize.query_pairs().into_owned().collect()
    }

    /// Um parâmetro da página de autorização.
    pub fn param(&self, name: &str) -> String {
        self.params()
            .remove(name)
            .unwrap_or_else(|| panic!("a página de autorização não tem `{name}`"))
    }

    /// A porta do callback local.
    pub fn callback_port(&self) -> u16 {
        Url::parse(&self.param("redirect_uri"))
            .unwrap()
            .port()
            .unwrap()
    }

    /// O navegador volta do emissor para o callback com esta query; devolve o status e o texto da
    /// página.
    pub async fn redirect(&self, query: &[(&str, &str)]) -> (u16, String) {
        let mut url = Url::parse(&self.param("redirect_uri")).unwrap();
        url.set_host(Some("127.0.0.1")).unwrap();
        url.query_pairs_mut().extend_pairs(query);
        get(url.as_str()).await
    }

    /// O resultado do login.
    pub async fn finish(self) -> Result<SignIn, LoginError> {
        tokio::time::timeout(PATIENCE, self.task)
            .await
            .expect("o login não terminou a tempo")
            .expect("a task do login entrou em pânico")
    }
}

/// Um `GET` como o do navegador: o status e o corpo.
pub async fn get(url: &str) -> (u16, String) {
    let response = reqwest::get(url).await.unwrap();
    let status = response.status().as_u16();
    (status, response.text().await.unwrap())
}
