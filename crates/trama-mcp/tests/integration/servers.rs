//! Os servidores de uma thread pela API do `trama-mcp`, contra o servidor falso por stdio: o
//! processo sobe só com o ambiente dado, e a busca espera a conexão.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use trama_mcp::{Launch, ServerConfig, Servers, Timeouts, Transport};

/// O perfil de cobertura do servidor falso, que é código de teste e fica fora da medição, vai para
/// a pasta dele: morto no meio da saída, ele deixaria um perfil pela metade, que impede a junção
/// dos perfis.
fn profile(dir: &Path) -> (String, String) {
    (
        "LLVM_PROFILE_FILE".to_owned(),
        dir.join("profile-%p.profraw").display().to_string(),
    )
}

fn server(dir: &Path, mut env: BTreeMap<String, String>) -> ServerConfig {
    fs::write(
        dir.join("server.json"),
        json!({"tools": [{"name": "echo", "description": "Echoes."}]}).to_string(),
    )
    .unwrap();
    env.extend([profile(dir)]);
    ServerConfig {
        name: "fake".to_owned(),
        transport: Transport::Stdio {
            command: env!("CARGO_BIN_EXE_trama-mcp-fake-server").to_owned(),
            args: vec![dir.display().to_string()],
            env,
        },
    }
}

fn launch(dir: &Path) -> Value {
    let entry = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("launch-")
        })
        .expect("o servidor não subiu");
    serde_json::from_slice(&fs::read(entry).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_starts_with_only_the_given_environment_and_its_own_on_top() {
    let script = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let servers = Servers::new(Launch {
        cwd: checkout.path().to_path_buf(),
        env: vec![
            (OsString::from("DADO"), OsString::from("da thread")),
            (OsString::from("TROCADO"), OsString::from("da thread")),
        ],
    });
    let own = BTreeMap::from([("TROCADO".to_owned(), "do servidor".to_owned())]);

    servers.reconcile(vec![server(script.path(), own)], Timeouts::default());
    let found = trama_mcp::search(&servers, "echo", None).await.unwrap();

    assert!(found.contains("### `fake__echo`"), "{found}");
    let launched = launch(script.path());
    // O runtime da medição de cobertura põe as variáveis dele no processo que sobe, e o macOS põe
    // o `__CF_USER_TEXT_ENCODING` no de um processo que carrega o CoreFoundation, como o do
    // cliente HTTP.
    let env: serde_json::Map<String, Value> = launched["env"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| !name.contains("LLVM_PROFILE") && *name != "__CF_USER_TEXT_ENCODING")
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    assert_eq!(
        Value::Object(env),
        json!({"DADO": "da thread", "TROCADO": "do servidor"})
    );
    assert_eq!(
        fs::canonicalize(launched["cwd"].as_str().unwrap()).unwrap(),
        fs::canonicalize(checkout.path()).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_removed_from_the_list_is_no_longer_searched() {
    let script = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let servers = Servers::new(Launch {
        cwd: checkout.path().to_path_buf(),
        env: Vec::new(),
    });
    servers.reconcile(
        vec![server(script.path(), BTreeMap::new())],
        Timeouts::default(),
    );
    assert!(!servers.is_empty());

    servers.reconcile(Vec::new(), Timeouts::default());

    assert!(servers.is_empty());
    assert_eq!(
        trama_mcp::search(&servers, "", None).await.unwrap(),
        "No MCP tools are available."
    );
}

/// Um servidor falso com o nome e o roteiro dados, numa pasta própria.
struct Fake {
    name: String,
    dir: tempfile::TempDir,
}

impl Fake {
    fn new(name: &str, script: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("server.json"), script.to_string()).unwrap();
        Self {
            name: name.to_owned(),
            dir,
        }
    }

    fn config(&self) -> ServerConfig {
        ServerConfig {
            name: self.name.clone(),
            transport: Transport::Stdio {
                command: env!("CARGO_BIN_EXE_trama-mcp-fake-server").to_owned(),
                args: vec![self.dir.path().display().to_string()],
                env: BTreeMap::from([profile(self.dir.path())]),
            },
        }
    }

    /// Troca o roteiro dos processos que subirem depois.
    fn rescript(&self, script: &Value) {
        fs::write(self.dir.path().join("server.json"), script.to_string()).unwrap();
    }

    /// As linhas que o servidor gravou no arquivo.
    /// As linhas completas: uma linha sem o fim ainda está sendo gravada pelo servidor.
    fn recorded(&self, file: &str) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join(file))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn echo_tools() -> Value {
    json!({"tools": [{
        "name": "echo",
        "description": "Echoes the text.",
        "input_schema": {
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
            "type": "object",
        },
    }]})
}

/// Os servidores destes falsos, já declarados, com estes tempos.
fn servers(fakes: &[&Fake], timeouts: Timeouts) -> (Servers, tempfile::TempDir) {
    let checkout = tempfile::tempdir().unwrap();
    let servers = Servers::new(Launch {
        cwd: checkout.path().to_path_buf(),
        env: Vec::new(),
    });
    servers.reconcile(fakes.iter().map(|fake| fake.config()).collect(), timeouts);
    (servers, checkout)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_search_filters_by_server_and_names_the_other_connected_ones() {
    let (a, b) = (Fake::new("a", &echo_tools()), Fake::new("b", &echo_tools()));
    let (servers, _checkout) = servers(&[&a, &b], Timeouts::default());

    let only_b = trama_mcp::search(&servers, "", Some("b")).await.unwrap();
    let missing = trama_mcp::search(&servers, "", Some("c")).await;

    assert!(
        only_b.starts_with("## Server `b`\n\n### `b__echo`"),
        "{only_b}"
    );
    assert!(!only_b.contains("`a__echo`"), "{only_b}");
    assert!(
        only_b.ends_with("\n\nOther connected servers: `a`."),
        "{only_b}"
    );
    assert_eq!(
        missing,
        Err("There is no MCP server named `c`. The servers are: `a`, `b`.".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_exact_tool_id_comes_first_with_its_schema() {
    let fake = Fake::new(
        "fake",
        &json!({"tools": [
            {"name": "echo_all", "description": "Echoes every echo."},
            {"name": "echo", "description": "Echoes."},
        ]}),
    );
    let (servers, _checkout) = servers(&[&fake], Timeouts::default());

    let found = trama_mcp::search(&servers, "fake__echo", None)
        .await
        .unwrap();

    assert!(
        found.starts_with("## Server `fake`\n\n### `fake__echo`\n\nEchoes.\n\n```json"),
        "{found}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_arguments_are_refused_at_the_root_and_null_arguments_are_an_empty_object() {
    let fake = Fake::new(
        "fake",
        &json!({"tools": [
            {"name": "echo", "input_schema": {"required": ["text"], "type": "object"}},
            {"name": "free"},
        ]}),
    );
    let (servers, checkout) = servers(&[&fake], Timeouts::default());

    let refused = trama_mcp::invoke(&servers, "fake__echo", json!({}), checkout.path()).await;
    let free = trama_mcp::invoke(&servers, "fake__free", Value::Null, checkout.path()).await;

    assert!(refused.is_error);
    assert_eq!(
        refused.content,
        "Arguments for tool fake__echo do not match its schema at /: \"text\" is a required \
         property"
    );
    assert_eq!(free, trama_mcp::Invoked::ok("```\n{}\n```"));
    assert_eq!(
        fake.recorded("calls.jsonl"),
        [json!({"name": "free", "arguments": {}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_server_rejects_says_why() {
    let fake = Fake::new(
        "fake",
        &json!({"tools": [
            {"name": "falha", "reply": {"fail": "sem permissão"}},
            {"name": "pede", "reply": {"input_required": true}},
        ]}),
    );
    let (servers, checkout) = servers(&[&fake], Timeouts::default());

    let failed = trama_mcp::invoke(&servers, "fake__falha", json!({}), checkout.path()).await;
    let asked = trama_mcp::invoke(&servers, "fake__pede", json!({}), checkout.path()).await;

    assert_eq!(
        failed,
        trama_mcp::Invoked::error(
            "MCP server fake rejected the call to fake__falha: sem permissão"
        )
    );
    assert_eq!(
        asked,
        trama_mcp::Invoked::error(
            "MCP server fake rejected the call to fake__pede: the server asked for input 10 \
             times without finishing the call"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_a_server_that_failed_to_connect_says_it_is_not_connected() {
    let fake = Fake::new("fake", &json!({"exit_at_start": 3}));
    let (servers, checkout) = servers(&[&fake], Timeouts::default());

    let invoked = trama_mcp::invoke(&servers, "fake__echo", json!({}), checkout.path()).await;

    assert!(invoked.is_error);
    assert!(
        invoked
            .content
            .starts_with("MCP server fake is not connected: it failed to connect: "),
        "{}",
        invoked.content
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_end_of_a_long_stderr_explains_the_failure() {
    let start = "COMEÇO DO STDERR ";
    let stderr = format!("{start}{}FIM DO STDERR", "x".repeat(4000));
    let fake = Fake::new("fake", &json!({"exit_at_start": 3, "stderr": stderr}));
    let (servers, _checkout) = servers(&[&fake], Timeouts::default());

    let found = trama_mcp::search(&servers, "", None).await.unwrap();

    assert!(found.contains("its stderr ends with: "), "{found}");
    assert!(found.ends_with("FIM DO STDERR."), "{found}");
    assert!(!found.contains(start), "{found}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_connect_timeout_the_server_still_connects() {
    let fake = Fake::new("fake", &echo_tools());
    let timeouts = Timeouts {
        connect: None,
        ..Timeouts::default()
    };
    let (servers, _checkout) = servers(&[&fake], timeouts);

    let found = trama_mcp::search(&servers, "echo", None).await.unwrap();

    assert!(found.contains("### `fake__echo`"), "{found}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dropped_midway_tells_the_server_it_was_cancelled() {
    let fake = Fake::new(
        "fake",
        &json!({"tools": [{"name": "lento", "reply": {"sleep_ms": 600_000}}]}),
    );
    let (servers, checkout) = servers(&[&fake], Timeouts::default());
    let servers = std::sync::Arc::new(servers);
    let images = checkout.path().to_path_buf();

    let call = {
        let servers = std::sync::Arc::clone(&servers);
        tokio::spawn(
            async move { trama_mcp::invoke(&servers, "fake__lento", json!({}), &images).await },
        )
    };
    wait_until(|| !fake.recorded("calls.jsonl").is_empty()).await;
    call.abort();

    wait_until(|| !fake.recorded("cancelled.jsonl").is_empty()).await;
    assert_eq!(
        fake.recorded("cancelled.jsonl"),
        [json!({"reason": "The Trama turn was cancelled."})]
    );
}

/// Quanto um teste espera uma condição antes de desistir: folga para a máquina carregada.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// Espera a condição valer, sem passar da [`PATIENCE`].
async fn wait_until(done: impl Fn() -> bool + Send + Sync) {
    tokio::time::timeout(PATIENCE, async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a condição não valeu a tempo");
}

fn dying_tools() -> Value {
    json!({"tools": [
        {"name": "morre", "reply": {"exit": 1}},
        {"name": "echo"},
    ]})
}

#[tokio::test(flavor = "multi_thread")]
async fn without_reconnections_a_lost_server_stays_unavailable() {
    let fake = Fake::new("fake", &dying_tools());
    let timeouts = Timeouts {
        max_reconnects: 0,
        ..Timeouts::default()
    };
    let (servers, checkout) = servers(&[&fake], timeouts);

    let lost = trama_mcp::invoke(&servers, "fake__morre", json!({}), checkout.path()).await;
    let after = trama_mcp::invoke(&servers, "fake__echo", json!({}), checkout.path()).await;

    assert!(lost.is_error, "{}", lost.content);
    assert_eq!(
        after,
        trama_mcp::Invoked::error("MCP server fake is not connected: its connection was lost")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reconnection_gives_up_after_the_configured_attempts() {
    let fake = Fake::new("fake", &dying_tools());
    let timeouts = Timeouts {
        max_reconnects: 2,
        ..Timeouts::default()
    };
    let (servers, checkout) = servers(&[&fake], timeouts);

    let lost = trama_mcp::invoke(&servers, "fake__morre", json!({}), checkout.path()).await;
    fake.rescript(&json!({"exit_at_start": 3}));
    let after = trama_mcp::invoke(&servers, "fake__echo", json!({}), checkout.path()).await;

    assert!(lost.is_error, "{}", lost.content);
    assert!(
        after.content.starts_with(
            "MCP server fake is not connected: it gave up after 2 reconnection attempts: it \
             failed to connect: "
        ),
        "{}",
        after.content
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wait_for_a_server_that_reconnects_stops_at_the_connect_timeout() {
    let fake = Fake::new("fake", &dying_tools());
    let (servers, checkout) = servers(&[&fake], Timeouts::default());

    let lost = trama_mcp::invoke(&servers, "fake__morre", json!({}), checkout.path()).await;
    // A reconexão fica presa num portão que nunca abre, e cada tentativa desiste depois de 1 s.
    let mut script = dying_tools();
    script["gate"] = json!(fake.dir.path().join("gate"));
    fake.rescript(&script);
    let short = Timeouts {
        connect: Some(std::time::Duration::from_secs(1)),
        max_reconnects: 50,
        ..Timeouts::default()
    };
    servers.reconcile(vec![fake.config()], short);
    let hook = hook_call(&servers, "fake", "echo").await;

    assert!(lost.is_error, "{}", lost.content);
    assert_eq!(
        hook,
        Err("o servidor MCP `fake` ainda está conectando".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_names_ten_servers_and_counts_the_rest() {
    let fakes: Vec<Fake> = (1..=12)
        .map(|n| Fake::new(&format!("s{n:02}"), &echo_tools()))
        .collect();
    let refs: Vec<&Fake> = fakes.iter().collect();
    let (servers, _checkout) = servers(&refs, Timeouts::default());

    let found = trama_mcp::search(&servers, "", Some("s01")).await.unwrap();
    let section = trama_mcp::prompt_section(&servers.names());

    assert!(
        found.ends_with(
            "Other connected servers: `s02`, `s03`, `s04`, `s05`, `s06`, `s07`, `s08`, `s09`, \
             `s10`, `s11` and 1 more."
        ),
        "{found}"
    );
    let named = section
        .lines()
        .filter(|line| line.starts_with("- "))
        .count();
    assert_eq!(named, 10, "{section}");
    assert!(
        section.contains("\n\n2 additional servers omitted.\n\n"),
        "{section}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_whose_id_passes_128_characters_is_left_out() {
    let long = "x".repeat(123);
    let fake = Fake::new(
        "fake",
        &json!({"tools": [{"name": long}, {"name": "x".repeat(122)}]}),
    );
    let (servers, _checkout) = servers(&[&fake], Timeouts::default());

    let found = trama_mcp::search(&servers, "", None).await.unwrap();

    assert!(
        found.contains(&format!("### `fake__{}`", "x".repeat(122))),
        "{found}"
    );
    assert!(!found.contains(&long), "{found}");
}

/// Chama a tool pelo nome, como um hook `mcp_tool`, com estes argumentos.
async fn hook_call(
    servers: &Servers,
    server: &str,
    tool: &str,
) -> Result<trama_mcp::Called, String> {
    let Value::Object(arguments) = json!({"a": 1}) else {
        unreachable!()
    };
    trama_mcp::call(servers, server, tool, arguments).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_call_gets_each_block_of_the_answer_as_a_line_of_text() {
    let image = json!({"type": "image", "data": "aGk=", "mimeType": "image/png"});
    let fake = Fake::new(
        "fake",
        &json!({"tools": [
            {"name": "eco"},
            {"name": "misto", "reply": {"result": {"content": [
                {"type": "text", "text": "primeiro"},
                image,
                {"type": "text", "text": "último"},
            ]}}},
            {"name": "ruim", "reply": {"result": {
                "content": [{"type": "text", "text": "deu errado"}],
                "isError": true,
            }}},
        ]}),
    );
    let (servers, _checkout) = servers(&[&fake], Timeouts::default());

    let echoed = hook_call(&servers, "fake", "eco").await;
    let mixed = hook_call(&servers, "fake", "misto").await;
    let failed = hook_call(&servers, "fake", "ruim").await;

    assert_eq!(
        echoed,
        Ok(trama_mcp::Called {
            text: "{\"a\":1}".to_owned(),
            is_error: false,
        })
    );
    assert_eq!(
        mixed,
        Ok(trama_mcp::Called {
            text: "primeiro\n[image]\núltimo".to_owned(),
            is_error: false,
        })
    );
    assert_eq!(
        failed,
        Ok(trama_mcp::Called {
            text: "deu errado".to_owned(),
            is_error: true,
        })
    );
    assert_eq!(
        fake.recorded("calls.jsonl")[0],
        json!({"name": "eco", "arguments": {"a": 1}})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_call_says_why_it_did_not_happen() {
    let fake = Fake::new(
        "fake",
        &json!({"tools": [
            {"name": "falha", "reply": {"fail": "sem permissão"}},
            {"name": "morre", "reply": {"exit": 3}},
        ]}),
    );
    let down = Fake::new("fora", &json!({"exit_at_start": 1, "stderr": "caiu"}));
    let (servers, _checkout) = servers(
        &[&fake, &down],
        Timeouts {
            max_reconnects: 0,
            ..Timeouts::default()
        },
    );

    let undeclared = hook_call(&servers, "nenhum", "eco").await;
    let missing = hook_call(&servers, "fake", "nenhuma").await;
    let rejected = hook_call(&servers, "fake", "falha").await;
    let unavailable = hook_call(&servers, "fora", "eco").await.unwrap_err();
    let closed = hook_call(&servers, "fake", "morre").await;

    assert_eq!(
        undeclared,
        Err("o servidor MCP `nenhum` não está declarado".to_owned())
    );
    assert_eq!(
        missing,
        Err("o servidor MCP `fake` não tem a tool `nenhuma`".to_owned())
    );
    assert_eq!(
        rejected,
        Err("o servidor MCP `fake` recusou a chamada: sem permissão".to_owned())
    );
    assert!(
        unavailable.starts_with("o servidor MCP `fora` não está conectado: "),
        "{unavailable}"
    );
    assert_eq!(
        closed,
        Err("o servidor MCP `fake` fechou a conexão durante a chamada".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_call_gives_up_on_a_tool_that_stays_silent_past_the_idle_time() {
    let fake = Fake::new(
        "fake",
        &json!({"tools": [{"name": "lenta", "reply": {"sleep_ms": 60_000}}]}),
    );
    let (servers, _checkout) = servers(
        &[&fake],
        Timeouts {
            stdio_idle: Some(std::time::Duration::from_millis(100)),
            ..Timeouts::default()
        },
    );

    let silent = hook_call(&servers, "fake", "lenta").await;

    assert_eq!(
        silent,
        Err(
            "a tool `lenta` do servidor MCP `fake` passou 100 ms sem responder nem mandar \
             progresso"
                .to_owned()
        )
    );
}

/// Um servidor com o prompt `revisar`, de dois argumentos, que devolve uma mensagem da pessoa e
/// uma do assistente.
fn reviewing() -> Value {
    json!({"prompts": [{
        "name": "revisar",
        "description": "Revisa um PR.",
        "arguments": [
            {"name": "pr", "description": "O número do PR.", "required": true},
            {"name": "foco"},
        ],
        "messages": [
            {"role": "user", "content": {"type": "text", "text": "Revise o PR {pr} com foco em {foco}."}},
            {"role": "assistant", "content": {"type": "text", "text": "Começo pelos testes."}},
        ],
    }]})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_is_found_by_name_with_its_arguments() {
    let fake = Fake::new("fake", &reviewing());
    let plain = Fake::new("simples", &echo_tools());
    let (servers, _checkout) = servers(&[&fake, &plain], Timeouts::default());

    let found = trama_mcp::prompt(&servers, "fake", "revisar").await;
    let missing = trama_mcp::prompt(&servers, "fake", "nada").await;
    let without = trama_mcp::prompt(&servers, "simples", "revisar").await;
    let undeclared = trama_mcp::prompt(&servers, "nenhum", "revisar").await;

    assert_eq!(
        found,
        Ok(Some(trama_mcp::McpPrompt {
            name: "revisar".to_owned(),
            description: Some("Revisa um PR.".to_owned()),
            arguments: vec![
                trama_mcp::PromptArgument {
                    name: "pr".to_owned(),
                    description: Some("O número do PR.".to_owned()),
                    required: true,
                },
                trama_mcp::PromptArgument {
                    name: "foco".to_owned(),
                    description: None,
                    required: false,
                },
            ],
        }))
    );
    assert_eq!(missing, Ok(None));
    assert_eq!(without, Ok(None));
    assert_eq!(
        undeclared,
        Err("o servidor MCP `nenhum` não está declarado".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_gets_the_arguments_in_its_fields_and_its_messages_in_order() {
    let fake = Fake::new("fake", &reviewing());
    let (servers, checkout) = servers(&[&fake], Timeouts::default());
    let arguments = BTreeMap::from([
        ("pr".to_owned(), "42".to_owned()),
        ("foco".to_owned(), "testes".to_owned()),
    ]);

    let got = trama_mcp::get_prompt(&servers, "fake", "revisar", &arguments, checkout.path()).await;
    let refused =
        trama_mcp::get_prompt(&servers, "fake", "nada", &BTreeMap::new(), checkout.path()).await;

    assert_eq!(
        got,
        Ok("Revise o PR 42 com foco em testes.\n\n[assistant]\nComeço pelos testes.".to_owned())
    );
    assert_eq!(
        refused,
        Err("o servidor MCP `fake` recusou o prompt `nada`: unknown prompt".to_owned())
    );
    assert_eq!(
        fake.recorded("prompts.jsonl"),
        [
            json!({"name": "revisar", "arguments": {"pr": "42", "foco": "testes"}}),
            json!({"name": "nada", "arguments": {}}),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_image_is_saved_as_a_file_of_the_thread() {
    let fake = Fake::new(
        "fake",
        &json!({"prompts": [{
            "name": "foto",
            "messages": [
                {"role": "user", "content": {"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"}},
            ],
        }]}),
    );
    let (servers, checkout) = servers(&[&fake], Timeouts::default());

    let got = trama_mcp::get_prompt(&servers, "fake", "foto", &BTreeMap::new(), checkout.path())
        .await
        .unwrap();

    let saved = fs::read_dir(checkout.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|extension| extension == "png"))
        .expect("a imagem não foi gravada");
    assert_eq!(fs::read(&saved).unwrap(), b"hello");
    assert!(
        got.starts_with(&format!("![MCP image]({})", saved.display())),
        "{got}"
    );
}

/// Quem responde nos testes: grava cada pergunta e responde sempre o mesmo.
struct Answering {
    asked: std::sync::Mutex<Vec<trama_mcp::Elicitation>>,
    reply: trama_mcp::ElicitationReply,
}

impl Answering {
    fn new(reply: trama_mcp::ElicitationReply) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            asked: std::sync::Mutex::new(Vec::new()),
            reply,
        })
    }

    fn asked(&self) -> Vec<trama_mcp::Elicitation> {
        self.asked.lock().unwrap().clone()
    }
}

impl trama_mcp::Elicitor for Answering {
    fn elicit(&self, elicitation: trama_mcp::Elicitation) -> trama_mcp::Elicited {
        self.asked.lock().unwrap().push(elicitation);
        let reply = self.reply.clone();
        Box::pin(async move { reply })
    }
}

/// Um servidor com a tool `pergunta`, que pergunta à pessoa com estes parâmetros.
fn asking(elicit: &Value, legacy: bool) -> Value {
    json!({"legacy": legacy, "tools": [{"name": "pergunta", "reply": {"elicit": elicit}}]})
}

fn name_form() -> Value {
    json!({
        "mode": "form",
        "message": "Qual o seu nome?",
        "requestedSchema": {
            "type": "object",
            "properties": {"nome": {"type": "string"}},
            "required": ["nome"],
        },
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_of_either_revision_reaches_the_one_who_answers_and_the_answer_the_server() {
    let modern = Fake::new("novo", &asking(&name_form(), false));
    let legacy = Fake::new("antigo", &asking(&name_form(), true));
    let (servers, checkout) = servers(&[&modern, &legacy], Timeouts::default());
    let content = json!({"nome": "Ana"}).as_object().cloned().unwrap();
    let answering = Answering::new(trama_mcp::ElicitationReply::Accept(Some(content)));
    let _guard = servers.answer_with(answering.clone());

    let new = trama_mcp::invoke(&servers, "novo__pergunta", json!({}), checkout.path()).await;
    let old = trama_mcp::invoke(&servers, "antigo__pergunta", json!({}), checkout.path()).await;

    let answer = json!({"action": "accept", "content": {"nome": "Ana"}});
    assert_eq!(new, trama_mcp::Invoked::ok(format!("```\n{answer}\n```")));
    assert_eq!(old, new);
    let declared = json!({"form": {}, "url": {}});
    for fake in [&modern, &legacy] {
        assert_eq!(
            fake.recorded("elicitations.jsonl"),
            [json!({"answer": answer, "elicitation": declared})]
        );
    }
    let asked = answering.asked();
    assert_eq!(
        asked
            .iter()
            .map(|asked| asked.server.as_str())
            .collect::<Vec<_>>(),
        ["novo", "antigo"]
    );
    assert_eq!(asked[0].message, "Qual o seu nome?");
    let trama_mcp::ElicitationKind::Form { schema } = &asked[0].kind else {
        panic!("{asked:?}");
    };
    assert_eq!(schema["properties"]["nome"]["type"], "string");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_anyone_to_answer_the_question_goes_as_a_decline() {
    let page = json!({
        "mode": "url",
        "message": "Entre na conta",
        "url": "https://example.com/entrar",
        "elicitationId": "login-1",
    });
    let fake = Fake::new("antigo", &asking(&page, true));
    let (servers, checkout) = servers(&[&fake], Timeouts::default());
    let answering = Answering::new(trama_mcp::ElicitationReply::Accept(None));

    let guard = servers.answer_with(answering.clone());
    let answered =
        trama_mcp::invoke(&servers, "antigo__pergunta", json!({}), checkout.path()).await;
    drop(guard);
    let unanswered =
        trama_mcp::invoke(&servers, "antigo__pergunta", json!({}), checkout.path()).await;

    assert_eq!(
        answered,
        trama_mcp::Invoked::ok("```\n{\"action\":\"accept\"}\n```")
    );
    assert_eq!(
        unanswered,
        trama_mcp::Invoked::ok("```\n{\"action\":\"decline\"}\n```")
    );
    assert_eq!(
        answering.asked(),
        [trama_mcp::Elicitation {
            server: "antigo".to_owned(),
            message: "Entre na conta".to_owned(),
            kind: trama_mcp::ElicitationKind::Url {
                url: "https://example.com/entrar".to_owned(),
                elicitation_id: "login-1".to_owned(),
            },
        }]
    );
}
