//! O `trama mcp list|add|remove|test` de ponta a ponta (I44 do grill do M4b): os servidores que
//! um turno no diretório atual usaria, a gravação nas settings da instância e do workspace e a
//! conexão de teste, contra o servidor MCP falso por HTTP do `trama-mcp`, que escuta em
//! `127.0.0.1`. O binário roda com `TRAMA_HOME` e HOME temporários.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{Cli, PATIENCE, output, output_with_stdin, stderr, stdout};
use serde_json::{Value, json};
use trama_core::SystemClock;
use trama_db::Db;

/// Um servidor MCP falso por HTTP no ar, que sai quando o valor é largado.
struct HttpFake {
    url: String,
    process: Child,
    _dir: tempfile::TempDir,
}

impl HttpFake {
    fn start(script: &Value) -> Self {
        let binary = Path::new(env!("CARGO_BIN_EXE_trama")).with_file_name("trama-mcp-fake-server");
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("server.json"), script.to_string()).unwrap();
        // O perfil de cobertura do servidor falso, que é código de teste e fica fora da medição,
        // vai para a pasta dele, longe dos que entram na junção.
        let process = Command::new(binary)
            .arg("--http")
            .arg(dir.path())
            .env("LLVM_PROFILE_FILE", dir.path().join("profile-%p.profraw"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let started = Instant::now();
        let port = loop {
            if let Ok(port) = fs::read_to_string(dir.path().join("port")) {
                break port.trim().to_owned();
            }
            assert!(started.elapsed() < PATIENCE, "o servidor falso não escutou");
            std::thread::sleep(Duration::from_millis(20));
        };
        Self {
            url: format!("http://127.0.0.1:{port}/mcp"),
            process,
            _dir: dir,
        }
    }
}

impl Drop for HttpFake {
    /// Fecha o stdin e espera o servidor sair sozinho, para ele gravar o perfil inteiro.
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let started = Instant::now();
        while matches!(self.process.try_wait(), Ok(None)) && started.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, contents.to_string()).unwrap();
}

fn read(file: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
}

/// Abre o projeto como workspace no banco da instância, como o `trama run` abriria.
fn open_workspace(cli: &Cli) {
    fs::create_dir_all(cli.instance()).unwrap();
    let mut db = Db::open(&cli.instance().join("trama.db"), SystemClock).unwrap();
    db.open_workspace(&cli.project()).unwrap();
}

/// O `trama mcp` com estes argumentos.
async fn mcp(cli: &Cli, args: &[&str]) -> std::process::Output {
    output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .arg("mcp")
            .args(args),
    )
    .await
}

fn instance_file(cli: &Cli) -> PathBuf {
    cli.instance().join("settings.json")
}

/// O arquivo de settings do workspace, pelo caminho sem symlinks que o banco guarda.
fn workspace_file(cli: &Cli) -> PathBuf {
    fs::canonicalize(cli.project())
        .unwrap()
        .join(".trama/settings.json")
}

#[tokio::test(flavor = "multi_thread")]
async fn add_writes_a_server_over_http_that_list_shows_and_remove_takes_out() {
    let cli = Cli::new();
    let file = instance_file(&cli);

    let added = mcp(
        &cli,
        &[
            "add",
            "remoto",
            "--url",
            "https://exemplo.com/mcp",
            "--header",
            "Authorization: Bearer ${TOKEN}",
        ],
    )
    .await;
    let listed = mcp(&cli, &["list"]).await;
    let written = read(&file);
    let removed = mcp(&cli, &["remove", "remoto"]).await;
    let again = mcp(&cli, &["remove", "remoto"]).await;

    assert_eq!(added.status.code(), Some(0), "{}", stderr(&added));
    assert_eq!(
        stdout(&added),
        format!("ok: o servidor MCP `remoto` está em {}\n", file.display())
    );
    assert_eq!(
        written["mcp"]["servers"]["remoto"],
        json!({
            "type": "http",
            "url": "https://exemplo.com/mcp",
            "headers": {"Authorization": "Bearer ${TOKEN}"},
        })
    );
    assert_eq!(
        stdout(&listed),
        format!(
            "remoto\thttp\thttps://exemplo.com/mcp\t{}\n",
            file.display()
        )
    );
    assert_eq!(removed.status.code(), Some(0), "{}", stderr(&removed));
    assert_eq!(read(&file)["mcp"]["servers"], json!({}));
    assert_eq!(again.status.code(), Some(2));
    assert_eq!(
        stderr(&again),
        format!("erro: não há servidor MCP `remoto` em {}\n", file.display())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn add_with_workspace_writes_a_stdio_server_to_the_workspace_and_refuses_the_same_name() {
    let cli = Cli::new();
    open_workspace(&cli);
    let file = workspace_file(&cli);

    let added = mcp(
        &cli,
        &[
            "add",
            "--workspace",
            "local",
            "--env",
            "NIVEL=debug",
            "--",
            "srv",
            "--porta",
            "3",
        ],
    )
    .await;
    let repeated = mcp(&cli, &["add", "--workspace", "local", "--", "outro"]).await;

    assert_eq!(added.status.code(), Some(0), "{}", stderr(&added));
    assert_eq!(
        read(&file)["mcp"]["servers"]["local"],
        json!({"command": "srv", "args": ["--porta", "3"], "env": {"NIVEL": "debug"}})
    );
    assert_eq!(repeated.status.code(), Some(2));
    assert_eq!(
        stderr(&repeated),
        format!(
            "erro: o servidor MCP `local` já está em {}; tire-o antes com `trama mcp remove \
             local`\n",
            file.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn add_refuses_what_does_not_make_a_server() {
    let cli = Cli::new();
    open_workspace(&cli);
    fs::create_dir_all(cli.dir.path().join("fora")).unwrap();

    let header = mcp(
        &cli,
        &[
            "add",
            "r",
            "--url",
            "https://e.com/mcp",
            "--header",
            "sem dois-pontos",
        ],
    )
    .await;
    let name = mcp(&cli, &["add", "___", "--url", "https://e.com/mcp"]).await;
    let outside = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .current_dir(cli.dir.path().join("fora"))
            .args([
                "mcp",
                "add",
                "--workspace",
                "r",
                "--url",
                "https://e.com/mcp",
            ]),
    )
    .await;

    assert_eq!(header.status.code(), Some(2));
    assert_eq!(
        stderr(&header),
        "erro: o header `sem dois-pontos` precisa ser `Nome: valor`\n"
    );
    assert_eq!(name.status.code(), Some(2));
    assert_eq!(
        stderr(&name),
        "erro: o servidor MCP `___` não vale: o nome do servidor MCP precisa ter uma letra ou um \
         número ASCII\n"
    );
    assert_eq!(outside.status.code(), Some(2));
    assert_eq!(
        stderr(&outside),
        "erro: o diretório atual não está num workspace; sem --workspace, o servidor vai para as \
         settings da instância\n"
    );
    assert!(!instance_file(&cli).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn list_shows_the_servers_of_the_claude_code_files_with_the_other_names_and_warnings() {
    let cli = Cli::new();
    open_workspace(&cli);
    write(
        &instance_file(&cli),
        &json!({"mcp": {"servers": {"remoto": {"url": "https://exemplo.com/mcp"}}}}),
    );
    let project = fs::canonicalize(cli.project()).unwrap().join(".mcp.json");
    write(
        &project,
        &json!({"mcpServers": {
            "copia": {"type": "http", "url": "https://EXEMPLO.com/mcp/"},
            "velho": {"type": "sse", "url": "https://velho.example/sse"},
            "local": {"command": "srv", "env": {"SEGREDO": "x"}},
        }}),
    );

    let text = mcp(&cli, &["list"]).await;
    let listed = mcp(&cli, &["list", "--json"]).await;

    assert_eq!(text.status.code(), Some(0), "{}", stderr(&text));
    assert_eq!(
        stdout(&text),
        format!(
            "remoto\thttp\thttps://exemplo.com/mcp\t{}\n\ttambém: copia\nlocal\tstdio\tsrv\t{}\n",
            instance_file(&cli).display(),
            project.display()
        )
    );
    assert_eq!(
        stderr(&text),
        format!(
            "aviso: o servidor MCP `velho` em {} fica de fora: o transporte SSE, que o MCP \
             deixou de usar, não é falado pelo Trama; use `http`\n",
            project.display()
        )
    );
    let json: Value = serde_json::from_str(&stdout(&listed)).unwrap();
    assert_eq!(
        json[1],
        json!({
            "name": "local",
            "transport": "stdio",
            "endpoint": "srv",
            "origin": "claude_project",
            "file": project.display().to_string(),
            "aliases": [],
            "env": ["SEGREDO"],
            "headers": [],
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_of_a_server_of_the_project_file_says_where_it_comes_from() {
    let cli = Cli::new();
    open_workspace(&cli);
    let project = fs::canonicalize(cli.project()).unwrap().join(".mcp.json");
    write(&project, &json!({"mcpServers": {"p": {"command": "srv"}}}));

    let removed = mcp(&cli, &["remove", "p"]).await;

    assert_eq!(removed.status.code(), Some(2));
    assert_eq!(
        stderr(&removed),
        format!(
            "erro: não há servidor MCP `p` em {}; ele vem de {}, que o `trama mcp` não muda\n",
            instance_file(&cli).display(),
            project.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_connects_to_the_server_and_lists_its_tools() {
    let fake = HttpFake::start(&json!({"tools": [
        {"name": "echo", "description": "Echoes."},
        {"name": "soma"},
    ]}));
    let cli = Cli::new();
    write(
        &instance_file(&cli),
        &json!({"mcp": {"enabled": false, "servers": {"remoto": {"url": fake.url}}}}),
    );

    let tested = mcp(&cli, &["test", "remoto"]).await;
    let listed = mcp(&cli, &["list"]).await;

    assert_eq!(tested.status.code(), Some(0), "{}", stderr(&tested));
    assert_eq!(stdout(&tested), "remoto__echo\nremoto__soma\n");
    assert_eq!(
        stderr(&tested),
        "ok: o servidor MCP `remoto` conectou; tools: 2\n"
    );
    assert_eq!(
        stderr(&listed),
        "aviso: a `mcp.enabled` desligada não deixa nenhum servidor conectar\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_of_a_server_that_asks_for_oauth_fails_pointing_to_issue_76() {
    let fake = HttpFake::start(&json!({"tools": [], "oauth": true}));
    let cli = Cli::new();
    write(
        &instance_file(&cli),
        &json!({"mcp": {"servers": {"remoto": {"url": fake.url}}}}),
    );

    let tested = mcp(&cli, &["test", "remoto"]).await;
    let unknown = mcp(&cli, &["test", "nenhum"]).await;

    assert_eq!(tested.status.code(), Some(1));
    assert_eq!(stdout(&tested), "");
    assert_eq!(
        stderr(&tested),
        "erro: o servidor MCP `remoto` não conectou: it requires an OAuth sign-in, which Trama \
         does not support yet (https://github.com/FelipeOFF/trama/issues/76)\n"
    );
    assert_eq!(unknown.status.code(), Some(2));
    assert_eq!(
        stderr(&unknown),
        "erro: não há servidor MCP `nenhum` no diretório atual; veja `trama mcp list`\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn list_shows_a_vault_secret_of_the_arguments_and_of_the_url_redacted() {
    const VALUE: &str = "ghp_valor_do_teste_42";
    let cli = Cli::new();
    let file = instance_file(&cli);
    let set = output_with_stdin(
        cli.auth().args(["secret", "set", "GITHUB_TOKEN"]),
        &format!("{VALUE}\n"),
    )
    .await;
    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    fs::write(
        &file,
        json!({"mcp": {"servers": {
            "local": {"command": "srv", "args": ["--token=${GITHUB_TOKEN}"]},
            "remoto": {"url": "https://exemplo.com/mcp?token=${GITHUB_TOKEN}"},
        }}})
        .to_string(),
    )
    .unwrap();

    let listed = output(cli.auth().args(["mcp", "list"])).await;
    let json = output(cli.auth().args(["mcp", "list", "--json"])).await;

    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    assert_eq!(
        stdout(&listed),
        format!(
            "local\tstdio\tsrv --token=[redacted:GITHUB_TOKEN]\t{file}\nremoto\thttp\t\
             https://exemplo.com/mcp?token=[redacted:GITHUB_TOKEN]\t{file}\n",
            file = file.display()
        )
    );
    assert_eq!(json.status.code(), Some(0), "{}", stderr(&json));
    let listed: Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(
        listed[0]["endpoint"],
        json!("srv --token=[redacted:GITHUB_TOKEN]")
    );
    for shown in [stdout(&json), stderr(&json)] {
        assert!(!shown.contains(VALUE), "{shown}");
    }
}
