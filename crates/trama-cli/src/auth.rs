//! O `trama auth`: as chaves de API, os logins por assinatura e o login do Claude Agent (H09).

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use trama_runtime::auth::{
    AgentError, Auth, AuthMethodKind, AuthState, AuthStatus, AuthTarget, CLAUDE_AGENT, DeviceCode,
    Found, LoginCommand, LoginError, LoginKind, ProviderId, SignIn, login_kind, provider_name,
};
use trama_runtime::environments::{EnvironmentName, EnvironmentSecret};
use trama_runtime::secrets::{EnvironmentCredential, Secrets};
use trama_runtime::{CancellationToken, Instance, Options, RuntimeError};

use crate::args::{AuthArgs, AuthCommand};
use crate::extensions::{self, OpenError};
use crate::{output, secret};

/// Por que o `trama auth` não terminou.
#[derive(Debug, thiserror::Error)]
enum AuthError {
    #[error("a chave está vazia: digite a chave ou passe-a pelo stdin")]
    EmptyKey,
    #[error("não foi possível ler a chave: {0}")]
    Stdin(io::Error),
    #[error("interrompido")]
    Interrupted,
    #[error("o login está indisponível: {0}")]
    Unavailable(String),
    #[error(transparent)]
    Login(#[from] LoginError),
    #[error("o Claude Agent não oferece login por terminal")]
    NoTerminalLogin,
    #[error("não foi possível abrir o login do Claude Agent: {0}")]
    Terminal(io::Error),
    #[error("o login do Claude Agent {}", exit_reason(*.0))]
    LoginFailed(ExitStatus),
    #[error("o Claude Agent não está instalado: entre com trama auth login {CLAUDE_AGENT}")]
    NotInstalled,
    #[error(transparent)]
    Agent(#[from] AgentError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error("a senha está vazia: digite a senha ou passe-a pelo stdin")]
    EmptyPassword,
    #[error("não foi possível ler a chave privada de {}: {source}", path.display())]
    KeyFile { path: PathBuf, source: io::Error },
    #[error(
        "{0} não é uma chave privada: passe o arquivo da chave, como o `~/.ssh/id_ed25519`, com \
         as linhas BEGIN e END"
    )]
    NotAKey(String),
    #[error("o --private-key só vale num env:<nome>")]
    KeyForProvider,
}

impl AuthError {
    const fn status(&self) -> u8 {
        match self {
            Self::EmptyKey
            | Self::EmptyPassword
            | Self::KeyFile { .. }
            | Self::NotAKey(_)
            | Self::KeyForProvider => output::USAGE,
            Self::Runtime(error) | Self::Open(OpenError::Runtime(error)) if error.is_usage() => {
                output::USAGE
            }
            Self::Interrupted => output::CANCELLED,
            _ => output::FAILED,
        }
    }
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: AuthArgs) -> u8 {
    let instance = match Instance::from_env() {
        Ok(instance) => instance,
        Err(error) => return failed(&AuthError::Runtime(error)),
    };
    let auth = Auth::new(instance.clone(), &Options::default());
    let result = match args.command {
        AuthCommand::Login {
            target: AuthTarget::Environment(name),
            private_key,
        } => environment_login(&name, private_key.as_deref()).await,
        AuthCommand::Login {
            private_key: Some(_),
            ..
        } => Err(AuthError::KeyForProvider),
        AuthCommand::Login {
            target: AuthTarget::ClaudeAgent,
            ..
        } => claude_login(&auth).await,
        AuthCommand::Login {
            target: AuthTarget::Provider(provider),
            ..
        } => login(&auth, provider).await,
        AuthCommand::Logout {
            target: AuthTarget::Environment(name),
        } => environment_logout(&name).await,
        AuthCommand::Logout { target } => logout(&auth, target).await,
        AuthCommand::Status => status(&auth, &Secrets::new(instance, &Options::default())).await,
    };
    match result {
        Ok(shown) => {
            print(&shown);
            output::COMPLETED
        }
        Err(error) => failed(&error),
    }
}

fn failed(error: &AuthError) -> u8 {
    let _ = writeln!(io::stderr(), "erro: {error}");
    error.status()
}

fn print(text: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

fn note(line: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "· {line}");
}

/// Guarda a senha do ambiente, ou a chave privada do arquivo, depois de conferir que as settings
/// do diretório atual declaram o ambiente.
async fn environment_login(
    name: &EnvironmentName,
    private_key: Option<&Path>,
) -> Result<String, AuthError> {
    let (runtime, dir) = extensions::open().await?;
    runtime.require_environment(dir.clone(), name).await?;
    let (secret, kept) = if let Some(path) = private_key {
        let key = read_key(path)?;
        (
            EnvironmentSecret::PrivateKey { key },
            "chave privada guardada",
        )
    } else {
        (
            EnvironmentSecret::Password {
                password: read_password(name).await?,
            },
            "senha guardada",
        )
    };
    runtime
        .store_environment_credential(dir, name, secret)
        .await?;
    Ok(format!("env:{name}: {kept}.\n"))
}

/// A senha do ambiente, sem eco num terminal ou da primeira linha do stdin.
async fn read_password(name: &EnvironmentName) -> Result<String, AuthError> {
    let password = secret::read(&format!("Senha de env:{name}"))
        .await
        .map_err(AuthError::Stdin)?
        .ok_or(AuthError::Interrupted)?;
    if password.is_empty() {
        return Err(AuthError::EmptyPassword);
    }
    Ok(password)
}

/// A chave privada do arquivo, ou do stdin com `-`, conferida pelas linhas BEGIN e END.
fn read_key(path: &Path) -> Result<String, AuthError> {
    let read = if path == Path::new("-") {
        let mut key = String::new();
        io::stdin().read_to_string(&mut key).map(|_| key)
    } else {
        std::fs::read_to_string(path)
    };
    let key = read.map_err(|source| AuthError::KeyFile {
        path: path.to_path_buf(),
        source,
    })?;
    let trimmed = key.trim();
    let framed = trimmed.starts_with("-----BEGIN ")
        && trimmed.ends_with("PRIVATE KEY-----")
        && trimmed.contains("PRIVATE KEY-----\n");
    if framed {
        Ok(format!("{trimmed}\n"))
    } else {
        Err(AuthError::NotAKey(path.display().to_string()))
    }
}

async fn environment_logout(name: &EnvironmentName) -> Result<String, AuthError> {
    let (runtime, dir) = extensions::open().await?;
    Ok(if runtime.remove_environment_credential(dir, name).await? {
        format!("env:{name}: credencial removida.\n")
    } else {
        format!("env:{name}: nenhuma credencial guardada.\n")
    })
}

async fn login(auth: &Auth, provider: ProviderId) -> Result<String, AuthError> {
    let signed_in = match login_kind(&provider) {
        LoginKind::ApiKey => return store_key(auth, &provider).await,
        LoginKind::Browser => {
            auth.chatgpt()
                .sign_in(show_browser, CancellationToken::new())
                .await?
        }
        LoginKind::DeviceCode if provider == ProviderId::Grok => {
            auth.grok()
                .sign_in(show_code, CancellationToken::new())
                .await?
        }
        LoginKind::DeviceCode => {
            auth.copilot()
                .sign_in(show_code, CancellationToken::new())
                .await?
        }
    };
    match signed_in {
        SignIn::SignedIn { account_id } => Ok(match account_id {
            Some(account) => format!("{provider}: login guardado (conta {account}).\n"),
            None => format!("{provider}: login guardado.\n"),
        }),
        SignIn::Unavailable { reason } => Err(AuthError::Unavailable(reason)),
    }
}

async fn store_key(auth: &Auth, provider: &ProviderId) -> Result<String, AuthError> {
    let key = secret::read(&format!("Chave de API ({provider})"))
        .await
        .map_err(AuthError::Stdin)?
        .ok_or(AuthError::Interrupted)?;
    if key.trim().is_empty() {
        return Err(AuthError::EmptyKey);
    }
    auth.store_key(provider, &key).await?;
    if let Some(Found::Environment(variable)) = auth.credential(provider).await? {
        note(format_args!(
            "a variável {variable} passa na frente da chave guardada"
        ));
    }
    Ok(format!("{provider}: chave de API guardada.\n"))
}

/// Mostra a página de autorização e, num terminal, a abre no navegador.
fn show_browser(url: &str) {
    note(browser_note(url));
    if io::stderr().is_terminal() {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let _ = std::process::Command::new(opener)
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

fn browser_note(url: &str) -> String {
    format!("abra esta página no navegador para entrar: {url}")
}

fn show_code(code: &DeviceCode) {
    note(code_note(code));
}

/// A página, o código e quanto ele vale, em minutos arredondados para cima.
fn code_note(code: &DeviceCode) -> String {
    format!(
        "abra {} e digite o código {} (vale {} min)",
        code.verification_uri,
        code.user_code,
        code.expires_in.as_secs().div_ceil(60)
    )
}

async fn logout(auth: &Auth, target: AuthTarget) -> Result<String, AuthError> {
    let provider = match target {
        AuthTarget::ClaudeAgent => {
            let agent = auth
                .claude_agent(false)
                .await?
                .ok_or(AuthError::NotInstalled)?;
            let status = agent.logout().await?;
            return Ok(format!("{CLAUDE_AGENT}  {}", agent_status(&status)));
        }
        AuthTarget::Environment(name) => return environment_logout(&name).await,
        AuthTarget::Provider(provider) => provider,
    };
    let removed = auth.remove(&provider).await?;
    if let Some(Found::Environment(variable)) = auth.credential(&provider).await? {
        note(format_args!("a variável {variable} continua valendo"));
    }
    Ok(if removed {
        format!("{provider}: credencial removida.\n")
    } else {
        format!("{provider}: nenhuma credencial guardada.\n")
    })
}

async fn claude_login(auth: &Auth) -> Result<String, AuthError> {
    let agent = auth
        .claude_agent(true)
        .await?
        .ok_or(AuthError::NotInstalled)?;
    let method = agent
        .auth_methods()
        .into_iter()
        .find(|method| method.kind == AuthMethodKind::Terminal)
        .ok_or(AuthError::NoTerminalLogin)?;
    let command = agent.terminal_login(&method.id)?;
    let exit = in_terminal(command).await?;
    if !exit.success() {
        return Err(AuthError::LoginFailed(exit));
    }
    let status = agent.restart_after_login().await?;
    Ok(format!("{CLAUDE_AGENT}  {}", agent_status(&status)))
}

/// Como o login por terminal saiu, quando não saiu com 0.
fn exit_reason(exit: ExitStatus) -> String {
    exit.code().map_or_else(
        || "foi interrompido".to_owned(),
        |code| format!("saiu com o código {code}"),
    )
}

/// Roda o login por terminal com o terminal deste processo e o ambiente do agente, só ele.
async fn in_terminal(command: LoginCommand) -> Result<ExitStatus, AuthError> {
    let running = tokio::task::spawn_blocking(move || {
        std::process::Command::new(&command.program)
            .args(&command.args)
            .env_clear()
            .envs(&command.env)
            .status()
    });
    match running.await {
        Ok(exit) => exit.map_err(AuthError::Terminal),
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

async fn status(auth: &Auth, secrets: &Secrets) -> Result<String, AuthError> {
    let mut text = String::new();
    for entry in auth.status().await {
        let _ = writeln!(
            text,
            "{:<13} {}",
            provider_name(&entry.provider),
            describe(&entry.found)
        );
    }
    match secrets.environment_credentials().await {
        Ok(environments) => {
            for (name, kept) in environments {
                let kept = match kept {
                    EnvironmentCredential::Password => "senha guardada",
                    EnvironmentCredential::PrivateKey => "chave privada guardada",
                };
                let _ = writeln!(text, "{:<13} {kept}", format!("env:{name}"));
            }
        }
        Err(error) => {
            let _ = writeln!(text, "{:<13} erro: {error}", "env:*");
        }
    }
    let agent = match auth.claude_agent(false).await {
        Ok(None) => "não instalado\n".to_owned(),
        Ok(Some(agent)) => match agent.auth_status().await {
            Ok(status) => agent_status(&status),
            Err(error) => format!("erro: {error}\n"),
        },
        Err(error) => format!("erro: {error}\n"),
    };
    let _ = write!(text, "{CLAUDE_AGENT:<14}{agent}");
    Ok(text)
}

/// De onde vem a credencial, numa linha.
fn describe(found: &Result<Option<Found>, String>) -> String {
    match found {
        Ok(None) => "sem credencial".to_owned(),
        Ok(Some(Found::Environment(variable))) => format!("variável de ambiente {variable}"),
        Ok(Some(Found::StoredKey)) => "chave guardada".to_owned(),
        Ok(Some(Found::StoredLogin {
            account: Some(account),
        })) => {
            format!("login guardado (conta {account})")
        }
        Ok(Some(Found::StoredLogin { account: None })) => "login guardado".to_owned(),
        Ok(Some(Found::OpenCodeCli(path))) => format!("CLI do OpenCode ({})", path.display()),
        Ok(Some(_)) => "credencial guardada".to_owned(),
        Err(error) => format!("erro: {error}"),
    }
}

/// O estado do login no Claude Agent e, embaixo, as contas dele.
fn agent_status(status: &AuthStatus) -> String {
    let state = match status.state {
        AuthState::Authenticated => "conectado",
        AuthState::Unauthenticated => "sem login: entre com trama auth login claude-agent",
        AuthState::NotRequired => "não precisa de login",
        AuthState::Unknown => "estado do login desconhecido",
    };
    let mut text = format!("{state}\n");
    for account in &status.accounts {
        let _ = write!(text, "{:<14}· {}", "", account.label);
        if let Some(email) = &account.email {
            let _ = write!(text, " <{email}>");
        }
        if account.active == Some(true) {
            text.push_str(" (em uso)");
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
