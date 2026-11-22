//! O `${NOME}` dos headers dos hooks `http` num turno de provider (I51, I55, I56 do grill do
//! M4b): uma variável do `allowedEnvVars` que o ambiente do hook não tem vem do cofre. Nas
//! settings da instância e nos arquivos pessoais, o segredo vai sempre; nas fontes que chegam
//! com o checkout, só liberado para o workspace, e sem liberação o header vai sem ele, com um
//! aviso. O cofre usa a chave na memória do teste, e o hook chama um servidor HTTP local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, TurnState};
use trama_runtime::TurnEvent;
use trama_runtime::secrets::SecretName;

/// Uma instância com o modelo no servidor local e um servidor HTTP para os hooks.
struct Scene {
    server: TestServer,
    endpoint: TestServer,
    env: Env,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let endpoint = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            endpoint,
            env,
        }
    }

    /// Guarda o segredo no cofre da instância.
    async fn keep(&self, name: &str, value: &str) {
        self.env
            .runtime
            .secrets()
            .set(&name.parse::<SecretName>().unwrap(), value)
            .await
            .unwrap();
    }

    fn checkout(&self) -> PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }

    /// Um hook `http` no `PreToolUse` do `Bash`, para o servidor local, com estes headers e
    /// estas variáveis.
    fn hook(&self, headers: &Value, allowed: &[&str]) -> Value {
        json!({ "PreToolUse": [{ "matcher": "Bash", "hooks": [{
            "type": "http",
            "url": self.url(),
            "headers": headers,
            "allowedEnvVars": allowed,
        }] }] })
    }

    fn url(&self) -> String {
        format!("{}/hook", self.endpoint.base_url())
    }

    /// Roda um turno em que o modelo chama o `terminal` uma vez e para. Devolve os eventos.
    async fn turn(&self) -> Vec<TurnEvent> {
        self.endpoint.reply(Reply::text(200, ""));
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": "true" }))
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (events, outcome) = finish(self.env.start("Rode").await).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        events
    }

    /// O header do último request que o hook mandou.
    fn header(&self, name: &str) -> Option<String> {
        let requests = self.endpoint.requests();
        let request = requests.last().expect("o hook não mandou nenhum request");
        request.header(name).map(str::to_owned)
    }
}

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

/// Os avisos dos segredos que ficaram de fora no turno.
fn withheld(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SecretWithheld { warning } => Some(warning.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_of_the_instance_gets_the_vault_secrets_that_its_allowed_variables_name() {
    let scene = Scene::new().await;
    scene.keep("TRAMA_TESTE_TOKEN", "token-do-cofre").await;
    scene.keep("TRAMA_TESTE_FORA", "fora-do-cofre").await;
    write(
        &scene.env.runtime.instance().settings(),
        &json!({ "hooks": scene.hook(
            &json!({
                "Authorization": "Bearer ${TRAMA_TESTE_TOKEN}",
                "X-Fora": "$TRAMA_TESTE_FORA",
            }),
            &["TRAMA_TESTE_TOKEN"],
        ) }),
    );

    let events = scene.turn().await;

    assert_eq!(
        scene.header("authorization").as_deref(),
        Some("Bearer token-do-cofre")
    );
    assert_eq!(scene.header("x-fora").as_deref(), Some(""));
    assert_eq!(withheld(&events), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_of_the_checkout_gets_a_vault_secret_only_released_for_the_workspace() {
    let scene = Scene::new().await;
    scene.keep("TRAMA_TESTE_TOKEN", "token-do-cofre").await;
    write(
        &scene.env.project().join(".claude/settings.json"),
        &json!({ "hooks": scene.hook(
            &json!({ "Authorization": "token=${TRAMA_TESTE_TOKEN};" }),
            &["TRAMA_TESTE_TOKEN"],
        ) }),
    );

    let events = scene.turn().await;

    assert_eq!(scene.header("authorization").as_deref(), Some("token=;"));
    assert_eq!(
        withheld(&events),
        [format!(
            "o segredo `TRAMA_TESTE_TOKEN` do cofre não está liberado para o workspace em {}, e o \
             `${{TRAMA_TESTE_TOKEN}}` dos headers do hook `{}` ficou vazio; para liberar, rode \
             `trama secret allow TRAMA_TESTE_TOKEN` no workspace",
            scene.checkout().display(),
            scene.url()
        )]
    );

    write(
        &scene.env.runtime.instance().settings(),
        &json!({ "secrets": { "TRAMA_TESTE_TOKEN": {
            "workspaces": [scene.checkout().display().to_string()],
        } } }),
    );

    let events = scene.turn().await;

    assert_eq!(
        scene.header("authorization").as_deref(),
        Some("token=token-do-cofre;")
    );
    assert_eq!(withheld(&events), Vec::<String>::new());
}
