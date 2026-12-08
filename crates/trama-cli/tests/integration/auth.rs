//! O `trama auth` de ponta a ponta: a chave guardada com a chave de cifra num arquivo da
//! instância de teste, o status por provider, o logout e o login do Claude Agent contra o agente
//! ACP falso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;

use common::anthropic::{message_end, message_start, text_block};
use common::copilot::{device_code as copilot_device_code, endpoint, tokens as copilot_tokens};
use common::login::{chatgpt_access, device_code, free_port, get, jwt, oauth_error, tokens};
use common::{
    Cli, FakeAgent, PATIENCE, Reply, TestServer, agent_handshake, default_catalog, output,
    output_with_stdin, stderr, stdout,
};
use rustix::pty::{self, OpenptFlags};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::ChildStderr;
use tokio::sync::oneshot;
use url::Url;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_login_appears_in_status_until_it_is_removed() {
    let cli = Cli::new();
    let login = output_with_stdin(
        cli.auth().args(["auth", "login", "custom:long-local"]),
        "segredo-custom\n",
    )
    .await;
    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));

    let status = output(
        cli.auth()
            .env_remove("TRAMA_CLAUDE_ACP_EXECUTABLE")
            .args(["auth", "status"]),
    )
    .await;
    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    assert!(
        stdout(&status).contains("custom:long-local chave guardada\n"),
        "{}",
        stdout(&status)
    );
    assert!(!stdout(&status).contains("segredo-custom"));

    let logout = output(cli.auth().args(["auth", "logout", "custom:long-local"])).await;
    assert_eq!(logout.status.code(), Some(0), "{}", stderr(&logout));
    let status = output(
        cli.auth()
            .env_remove("TRAMA_CLAUDE_ACP_EXECUTABLE")
            .args(["auth", "status"]),
    )
    .await;
    assert!(!stdout(&status).contains("custom:long-local"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_typed_into_login_is_stored_and_used_by_the_next_run() {
    let server = TestServer::start().await;
    server.always("GET", "/v1/models", default_catalog());
    server.reply(answer("Oi"));
    let cli = Cli::new();

    let login = output_with_stdin(
        cli.auth().args(["auth", "login", "anthropic"]),
        "chave-guardada\n",
    )
    .await;
    let run = output(
        cli.auth()
            .env("ANTHROPIC_BASE_URL", server.base_url())
            .args(["run", "Oi"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert_eq!(stdout(&login), "Anthropic: chave de API guardada.\n");
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(
        server.requests()[0].header("x-api-key"),
        Some("chave-guardada")
    );
    let stored = std::fs::read(cli.instance().join("credentials.enc")).unwrap();
    assert!(
        !String::from_utf8_lossy(&stored).contains("chave-guardada"),
        "a chave fica cifrada"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_typesafe_key_of_the_jev_is_stored_by_login_and_shown_by_status() {
    let cli = Cli::new();

    let login = output_with_stdin(
        cli.auth().args(["auth", "login", "typesafe"]),
        "chave-da-typesafe\n",
    )
    .await;
    let status = output(cli.auth().args(["auth", "status"])).await;

    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert_eq!(stdout(&login), "TypeSafe: chave de API guardada.\n");
    assert!(
        stdout(&status).contains("\ntypesafe      chave guardada\n"),
        "{}",
        stdout(&status)
    );
    assert!(!stdout(&status).contains("chave-da-typesafe"));
}

#[tokio::test(flavor = "multi_thread")]
async fn status_says_where_each_credential_comes_from() {
    let cli = Cli::new();
    let opencode = cli.home().join(".local/share/opencode/auth.json");
    std::fs::create_dir_all(opencode.parent().unwrap()).unwrap();
    std::fs::write(
        &opencode,
        json!({ "opencode": { "type": "api", "key": "oc-1" } }).to_string(),
    )
    .unwrap();
    let stored = output_with_stdin(cli.auth().args(["auth", "login", "openai"]), "chave\n").await;
    assert_eq!(stored.status.code(), Some(0), "{}", stderr(&stored));

    let status = output(
        cli.auth()
            .env("ANTHROPIC_API_KEY", "do-ambiente")
            .env_remove("TRAMA_CLAUDE_ACP_EXECUTABLE")
            .args(["auth", "status"]),
    )
    .await;

    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    assert_eq!(
        stdout(&status),
        format!(
            "anthropic     variável de ambiente ANTHROPIC_API_KEY\n\
             openai        chave guardada\n\
             google        sem credencial\n\
             openrouter    sem credencial\n\
             opencode      CLI do OpenCode ({})\n\
             opencode-go   sem credencial\n\
             chatgpt       sem credencial\n\
             grok          sem credencial\n\
             xai           sem credencial\n\
             copilot       sem credencial\n\
             typesafe      sem credencial\n\
             claude-agent  não instalado\n",
            opencode.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn logout_removes_the_stored_key_and_warns_about_the_variable_that_still_counts() {
    let cli = Cli::new();
    let stored =
        output_with_stdin(cli.auth().args(["auth", "login", "anthropic"]), "chave\n").await;
    assert_eq!(stored.status.code(), Some(0), "{}", stderr(&stored));

    let first = output(cli.auth().env("ANTHROPIC_API_KEY", "do-ambiente").args([
        "auth",
        "logout",
        "anthropic",
    ]))
    .await;
    let second = output(cli.auth().args(["auth", "logout", "anthropic"])).await;
    let status = output(
        cli.auth()
            .env_remove("TRAMA_CLAUDE_ACP_EXECUTABLE")
            .args(["auth", "status"]),
    )
    .await;

    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert_eq!(stdout(&first), "Anthropic: credencial removida.\n");
    assert!(
        stderr(&first).contains("a variável ANTHROPIC_API_KEY continua valendo"),
        "{}",
        stderr(&first)
    );
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    assert_eq!(stdout(&second), "Anthropic: nenhuma credencial guardada.\n");
    assert!(
        stdout(&status).starts_with("anthropic     sem credencial\n"),
        "{}",
        stdout(&status)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_provider_or_an_empty_key_is_a_usage_error() {
    let cli = Cli::new();

    let unknown = output(cli.auth().args(["auth", "login", "nao-existe"])).await;
    let empty = output_with_stdin(cli.auth().args(["auth", "login", "anthropic"]), "\n").await;

    assert_eq!(unknown.status.code(), Some(2), "{}", stderr(&unknown));
    assert!(
        stderr(&unknown).contains("anthropic"),
        "{}",
        stderr(&unknown)
    );
    assert_eq!(empty.status.code(), Some(2), "{}", stderr(&empty));
    assert!(
        stderr(&empty).contains("a chave está vazia"),
        "{}",
        stderr(&empty)
    );
    assert!(!cli.instance().join("credentials.enc").exists());
}

/// Os roteiros do agente falso, um por processo: o handshake seguido destes passos.
fn launches(steps: &[Value]) -> Value {
    Value::Array(steps.to_vec())
}

/// O handshake do agente seguido destes passos.
fn agent(steps: &[Value]) -> Value {
    let mut script = agent_handshake().as_array().unwrap().clone();
    script.extend(steps.iter().cloned());
    Value::Array(script)
}

fn accounts() -> Value {
    json!({
        "state": "authenticated",
        "accounts": [
            { "label": "Claude Max", "email": "pessoa@example.com", "active": true },
            { "label": "Chave de API" },
        ],
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_claude_agent_login_runs_in_the_terminal_and_the_agent_restarts_with_it() {
    let fake = FakeAgent::new(launches(&[
        agent(&[]),
        json!([{ "exit": 0 }]),
        agent(&[
            json!({ "expect": "auth/status" }),
            json!({ "reply": accounts() }),
        ]),
    ]));
    let cli = Cli::new();

    let login = output(
        cli.auth()
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", fake.executable())
            .env("ANTHROPIC_API_KEY", "nao-vai-para-o-agente")
            .args(["auth", "login", "claude-agent"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert_eq!(
        stdout(&login),
        "claude-agent  conectado\n\
         \x20             · Claude Max <pessoa@example.com> (em uso)\n\
         \x20             · Chave de API\n"
    );
    let terminal = fake.launch(1);
    assert_eq!(
        terminal["args"].as_array().unwrap().last(),
        Some(&json!("--cli"))
    );
    assert_eq!(terminal["env"]["CLAUDE_LOGIN"], "1");
    assert_eq!(terminal["env"]["ANTHROPIC_API_KEY"], Value::Null);
    assert_eq!(fake.methods(2), ["initialize", "auth/status"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_agent_login_that_fails_in_the_terminal_exits_with_one() {
    let fake = FakeAgent::new(launches(&[agent(&[]), json!([{ "exit": 3 }])]));
    let cli = Cli::new();

    let login = output(
        cli.auth()
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", fake.executable())
            .args(["auth", "login", "claude-agent"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(1));
    assert!(
        stderr(&login).contains("o login do Claude Agent saiu com o código 3"),
        "{}",
        stderr(&login)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn status_shows_the_claude_agent_login_and_logout_signs_out_of_it() {
    let fake = FakeAgent::new(launches(&[
        agent(&[
            json!({ "expect": "auth/status" }),
            json!({ "reply": accounts() }),
        ]),
        agent(&[
            json!({ "expect": "auth/logout" }),
            json!({ "reply": {} }),
            json!({ "expect": "auth/status" }),
            json!({ "reply": { "state": "unauthenticated" } }),
        ]),
    ]));
    let cli = Cli::new();

    let status = output(
        cli.auth()
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", fake.executable())
            .args(["auth", "status"]),
    )
    .await;
    let logout = output(
        cli.auth()
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", fake.executable())
            .args(["auth", "logout", "claude-agent"]),
    )
    .await;

    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    assert!(
        stdout(&status).ends_with(
            "claude-agent  conectado\n\
             \x20             · Claude Max <pessoa@example.com> (em uso)\n\
             \x20             · Chave de API\n"
        ),
        "{}",
        stdout(&status)
    );
    assert_eq!(logout.status.code(), Some(0), "{}", stderr(&logout));
    assert_eq!(
        stdout(&logout),
        "claude-agent  sem login: entre com trama auth login claude-agent\n"
    );
    assert_eq!(
        fake.methods(1),
        ["initialize", "auth/logout", "auth/status"]
    );
}

const CAPTURE_END: &[u8] = b"__TRAMA_PTY_CAPTURE_END__";

/// Um pseudo-terminal: o lado do teste e o lado que o processo recebe como stdin.
struct Pty {
    master: File,
    terminal: File,
}

impl Pty {
    fn open() -> Self {
        let master = pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        pty::grantpt(&master).unwrap();
        pty::unlockpt(&master).unwrap();
        let terminal = pty::ptsname(&master, Vec::new()).unwrap();
        Self {
            master: File::from(master),
            terminal: OpenOptions::new()
                .read(true)
                .write(true)
                .open(PathBuf::from(terminal.into_string().unwrap()))
                .unwrap(),
        }
    }

    /// O stdin de um processo neste terminal.
    fn stdin(&self) -> Stdio {
        Stdio::from(self.terminal.try_clone().unwrap())
    }

    /// Captura a saída até o marcador escrito depois de o processo terminar.
    fn capture(&self) -> oneshot::Receiver<Vec<u8>> {
        let (sender, received) = oneshot::channel();
        let mut master = self.master.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut shown = Vec::new();
            let mut piece = [0; 256];
            while let Ok(read @ 1..) = master.read(&mut piece) {
                shown.extend_from_slice(&piece[..read]);
                if shown.ends_with(CAPTURE_END) {
                    let _ = sender.send(shown);
                    return;
                }
            }
        });
        received
    }

    async fn finish_capture(&self, received: oneshot::Receiver<Vec<u8>>) -> String {
        (&self.terminal).write_all(CAPTURE_END).unwrap();
        let shown = tokio::time::timeout(PATIENCE, received)
            .await
            .expect("o marcador não chegou ao terminal")
            .expect("a captura do terminal parou antes do marcador");
        String::from_utf8(shown).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_terminal_the_key_is_typed_without_echo() {
    for (id, name) in [("anthropic", "Anthropic"), ("xai", "xAI")] {
        login_without_echo(id, name).await;
    }
}

async fn login_without_echo(id: &str, name: &str) {
    let cli = Cli::new();
    let mut pty = Pty::open();
    let shown = pty.capture();
    let mut child = cli
        .auth()
        .args(["auth", "login", id])
        .stdin(pty.stdin())
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();
    let mut asked = Vec::new();
    let prompt = format!("Chave de API ({name}): ");
    tokio::time::timeout(PATIENCE, async {
        while !String::from_utf8_lossy(&asked).contains(&prompt) {
            let mut piece = [0; 64];
            let read = err.read(&mut piece).await.unwrap();
            assert_ne!(read, 0, "o stderr fechou antes do rótulo");
            asked.extend_from_slice(&piece[..read]);
        }
    })
    .await
    .expect("o rótulo não chegou ao stderr");

    pty.master.write_all(b"chave-do-terminal\n").unwrap();
    let login = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .expect("o trama não terminou a tempo")
        .unwrap();
    let shown = pty.finish_capture(shown).await;
    let status = output(
        cli.auth()
            .env_remove("TRAMA_CLAUDE_ACP_EXECUTABLE")
            .args(["auth", "status"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(0));
    assert_eq!(stdout(&login), format!("{name}: chave de API guardada.\n"));
    assert!(
        !shown.contains("chave-do-terminal"),
        "o terminal mostrou: {shown:?}"
    );
    assert!(
        stdout(&status).lines().any(|line| line
            .strip_prefix(id)
            .is_some_and(|rest| rest.trim() == "chave guardada")),
        "{}",
        stdout(&status)
    );
}

/// Lê o stderr até chegar uma linha que contém `text`, e devolve essa linha.
async fn line_with(err: &mut ChildStderr, text: &str) -> String {
    let mut shown = Vec::new();
    tokio::time::timeout(PATIENCE, async {
        loop {
            let lines = String::from_utf8_lossy(&shown).into_owned();
            if let Some(line) = lines.lines().find(|line| line.contains(text))
                && lines.contains(&format!("{line}\n"))
            {
                return line.to_owned();
            }
            let mut piece = [0; 256];
            let read = err.read(&mut piece).await.unwrap();
            assert_ne!(read, 0, "o stderr fechou antes de {text:?}: {lines}");
            shown.extend_from_slice(&piece[..read]);
        }
    })
    .await
    .expect("a linha não chegou ao stderr")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chatgpt_login_shows_the_page_and_keeps_the_login_when_the_browser_returns() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-42"), Some("rt-1"), Some(3600)));
    let cli = Cli::new();
    let port = free_port().to_string();
    let mut child = cli
        .auth()
        .env("TRAMA_CHATGPT_ISSUER", issuer.base_url())
        .env("TRAMA_CHATGPT_CALLBACK_PORT", &port)
        .args(["auth", "login", "chatgpt"])
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();

    let line = line_with(&mut err, "para entrar: ").await;
    let page = Url::parse(line.split_once("para entrar: ").unwrap().1).unwrap();
    let params: HashMap<String, String> = page.query_pairs().into_owned().collect();
    let mut back = Url::parse(&params["redirect_uri"]).unwrap();
    back.set_host(Some("127.0.0.1")).unwrap();
    back.query_pairs_mut()
        .extend_pairs([("code", "code-1"), ("state", params["state"].as_str())]);
    let (returned, _) = get(back.as_str()).await;
    let login = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .expect("o trama não terminou a tempo")
        .unwrap();
    let status = output(
        cli.auth()
            .env_remove("TRAMA_CLAUDE_ACP_EXECUTABLE")
            .args(["auth", "status"]),
    )
    .await;

    assert_eq!(page.path(), "/oauth/authorize");
    assert_eq!(back.port().unwrap().to_string(), port);
    assert_eq!(returned, 200);
    assert_eq!(login.status.code(), Some(0));
    assert_eq!(stdout(&login), "ChatGPT: login guardado (conta acct-42).\n");
    assert_eq!(issuer.requests()[0].path, "/oauth/token");
    assert!(
        stdout(&status).contains("chatgpt       login guardado (conta acct-42)\n"),
        "{}",
        stdout(&status)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_grok_login_shows_the_device_code_and_keeps_the_login() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(tokens(
        &jwt(json!({ "sub": "user-1" })),
        Some("rt-grok"),
        Some(3600),
    ));
    let cli = Cli::new();

    let login = output(
        cli.auth()
            .env("TRAMA_GROK_ISSUER", issuer.base_url())
            .args(["auth", "login", "grok"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert_eq!(stdout(&login), "Grok: login guardado.\n");
    assert_eq!(
        stderr(&login),
        "· abra https://accounts.x.ai/device e digite o código ABCD-1234 (vale 10 min)\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_copilot_login_shows_the_device_code_and_keeps_the_login() {
    let github = TestServer::start().await;
    github.reply(copilot_device_code(&github, 0));
    github.reply(copilot_tokens("ghu_acesso", "ghr_renovacao", 28_800));
    github.reply(endpoint("https://api.individual.githubcopilot.com"));
    let cli = Cli::new();

    let login = output(
        cli.auth()
            .env("TRAMA_GITHUB_URL", github.base_url())
            .args(["auth", "login", "copilot"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert_eq!(stdout(&login), "GitHub Copilot: login guardado.\n");
    assert!(stderr(&login).contains("WDJB-MJHT"), "{}", stderr(&login));
    let paths: Vec<_> = github
        .requests()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(
        paths,
        [
            "/login/device/code",
            "/login/oauth/access_token",
            "/graphql"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_issuer_that_refuses_the_client_leaves_the_login_unavailable_with_the_reason() {
    let issuer = TestServer::start().await;
    issuer.reply(oauth_error(401, "invalid_client", "Client not allowed"));
    let cli = Cli::new();

    let login = output(
        cli.auth()
            .env("TRAMA_GROK_ISSUER", issuer.base_url())
            .args(["auth", "login", "grok"]),
    )
    .await;

    assert_eq!(login.status.code(), Some(1));
    assert!(
        stderr(&login).contains("o login está indisponível: o Grok recusou o cliente do Trama"),
        "{}",
        stderr(&login)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_stored_while_the_variable_is_set_warns_that_the_variable_comes_first() {
    let cli = Cli::new();

    let login = output_with_stdin(
        cli.auth()
            .env("OPENAI_API_KEY", "do-ambiente")
            .args(["auth", "login", "openai"]),
        "guardada\n",
    )
    .await;

    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert_eq!(
        stderr(&login),
        "· a variável OPENAI_API_KEY passa na frente da chave guardada\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn status_shows_why_the_claude_agent_could_not_answer() {
    let fake = FakeAgent::new(launches(&[agent(&[
        json!({ "expect": "auth/status" }),
        json!({ "fail": { "code": -32603, "message": "quebrou" } }),
    ])]));
    let cli = Cli::new();

    let failing = output(
        cli.auth()
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", fake.executable())
            .args(["auth", "status"]),
    )
    .await;
    let relative = output(
        cli.auth()
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", "claude-agent-acp")
            .args(["auth", "status"]),
    )
    .await;

    assert_eq!(failing.status.code(), Some(0), "{}", stderr(&failing));
    let last = stdout(&failing).lines().last().unwrap().to_owned();
    assert!(
        last.starts_with("claude-agent  erro: ") && last.contains("quebrou"),
        "{last}"
    );
    let last = stdout(&relative).lines().last().unwrap().to_owned();
    assert!(
        last.starts_with("claude-agent  erro: ") && last.contains("caminho absoluto"),
        "{last}"
    );
}
