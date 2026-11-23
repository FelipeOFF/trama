//! O aviso de checkout compartilhado pela API do runtime (#127, K04 a K07 e ADR 0007): outra
//! thread com turno aberto e reserva viva no mesmo checkout vira um evento para a pessoa e um bloco
//! `<checkout-threads>` no fim do contexto do agente, mandado só quando o conjunto muda e de volta
//! depois de uma compactação. A outra thread é gravada por outra conexão ao banco, como a de outro
//! processo, com o mesmo relógio parado do runtime.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::sync::{Arc, Mutex};

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{compaction_block, message_end, message_start, text_block};
use common::{Env, Piece, Reply, TestServer, finish, next, system_text, tool_use_block};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{CheckoutId, LeaseOwnerId, ModelRef, Thread, ThreadId, Turn, TurnState};
use trama_db::{CheckoutThread, Db};
use trama_runtime::{ModelSpec, Prompt, TurnEvent, TurnHandle};

/// O começo do bloco do agente.
const BLOCK: &str = "<checkout-threads>";

/// A frase do bloco de quem ficou sozinho no checkout.
const ALONE: &str = "No other Trama thread has an open turn in this checkout now.";

const TTL: std::time::Duration = std::time::Duration::from_secs(30);

fn done() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Uma rodada que manda `text`, espera o teste liberar e pede o `read_file` do `a.txt`.
fn reading(id: &str, text: &str, release: &Arc<Notify>) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]))
        .then(Piece::Wait(Arc::clone(release)))
        .then(Piece::Bytes(
            (tool_use_block(1, id, "read_file", &json!({ "path": "a.txt" }))
                + &message_end("tool_use", 5))
                .into_bytes(),
        ))
}

/// O runtime de teste com o projeto aberto e a conexão de "outro processo" ao mesmo banco.
struct Scene {
    server: TestServer,
    env: Env,
    checkout: CheckoutId,
    /// A conexão de "outro processo", atrás de um mutex para a cena ser `Sync`.
    other: Mutex<Db>,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self::around(server, env).await
    }

    async fn around(server: TestServer, env: Env) -> Self {
        std::fs::write(env.project().join("a.txt"), "conteúdo\n").unwrap();
        let checkout = env
            .runtime
            .open_workspace(env.project())
            .await
            .unwrap()
            .opened
            .checkout
            .id;
        let other = Db::open(&env.runtime.instance().database(), Arc::clone(&env.clock)).unwrap();
        Self {
            server,
            env,
            checkout,
            other: Mutex::new(other),
        }
    }

    /// Outra thread no checkout, com um turno aberto e reservado agora por outro processo.
    fn working(&self, title: Option<&str>) -> (Thread, Turn) {
        let mut other = self.other.lock().unwrap();
        let thread = other.create_thread(self.checkout, title).unwrap();
        let (turn, _) = other
            .submit_prompt(
                thread.id,
                common::text_blocks("trabalhe"),
                ModelRef::new("anthropic", "claude-opus-5-5"),
                thread.mutation_version,
            )
            .unwrap()
            .turn()
            .unwrap();
        other.claim_turn(turn.id, LeaseOwnerId::new(), TTL).unwrap();
        drop(other);
        (thread, turn)
    }

    /// Encerra o turno da outra thread, cancelado.
    fn stop(&self, thread: &Thread, turn: &Turn) {
        let mut other = self.other.lock().unwrap();
        let version = other.thread(thread.id).unwrap().mutation_version;
        other
            .advance_turn(turn.id, TurnState::Cancelled, None, version)
            .unwrap();
    }

    async fn start(&self, prompt: &str) -> TurnHandle {
        self.env
            .runtime
            .start_thread(self.checkout, Prompt::text(prompt))
            .await
            .unwrap()
    }

    async fn again(&self, thread: ThreadId, prompt: &str) -> Vec<TurnEvent> {
        let handle = self
            .env
            .runtime
            .prompt_thread(thread, Prompt::text(prompt))
            .await
            .unwrap()
            .started()
            .unwrap();
        finish(handle).await.0
    }

    /// Os corpos dos requests de conversa, sem os de título.
    fn requests(&self) -> Vec<Value> {
        self.server
            .requests()
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/messages")
            .filter(|request| !common::server::is_title_request(request))
            .map(common::Recorded::json)
            .collect()
    }
}

fn blocks(body: &Value) -> usize {
    body.to_string().matches(BLOCK).count()
}

fn notices(events: &[TurnEvent]) -> Vec<Vec<CheckoutThread>> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::CheckoutThreads { threads } => Some(threads.clone()),
            _ => None,
        })
        .collect()
}

fn listed(thread: &Thread) -> CheckoutThread {
    CheckoutThread {
        thread: thread.id,
        title: thread.title.clone(),
        same_folder: true,
        remotes: Vec::new(),
    }
}

/// O texto da última mensagem do request.
fn last_text(body: &Value) -> String {
    body["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string()
}

/// As mensagens do request sem os marcadores de cache, que andam entre os requests.
fn without_cache(body: &Value) -> Vec<Value> {
    fn strip(value: &Value) -> Value {
        match value {
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .filter(|(key, _)| *key != "cache_control")
                    .map(|(key, value)| (key.clone(), strip(value)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(strip).collect()),
            other => other.clone(),
        }
    }
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(strip)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn another_thread_working_in_the_checkout_reaches_the_person_and_the_end_of_the_context() {
    let scene = Scene::new().await;
    let (other, _) = scene.working(Some("Refatora o \"parser\""));
    scene.server.reply(done());

    let (events, _) = finish(scene.start("Oi").await).await;

    assert_eq!(notices(&events), [vec![listed(&other)]]);
    let requests = scene.requests();
    let sent = last_text(&requests[0]);
    assert!(sent.contains(BLOCK), "{sent}");
    assert!(
        sent.contains(r#"\"Refatora o \\\"parser\\\"\""#),
        "o título vai entre aspas: {sent}"
    );
    assert!(
        !system_text(&requests[0])
            .unwrap()
            .contains("checkout-threads")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_without_title_goes_to_the_agent_by_the_start_of_its_id() {
    let scene = Scene::new().await;
    let (other, _) = scene.working(None);
    scene.server.reply(done());

    finish(scene.start("Oi").await).await;

    let sent = last_text(&scene.requests()[0]);
    let short = &other.id.to_string()[..8];
    assert!(sent.contains(&format!("- thread {short}\\n")), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_block_goes_only_when_the_set_changes_and_tells_the_agent_when_it_is_alone() {
    let scene = Scene::new().await;
    let (other, turn) = scene.working(Some("outra"));
    for _ in 0..4 {
        scene.server.reply(done());
    }

    let first = scene.start("Oi").await;
    let thread = first.thread();
    finish(first).await;
    let second = scene.again(thread, "de novo").await;
    scene.stop(&other, &turn);
    let third = scene.again(thread, "e agora").await;
    let fourth = scene.again(thread, "fim").await;

    let requests = scene.requests();
    let counts: Vec<usize> = requests.iter().map(blocks).collect();
    assert_eq!(counts, [1, 1, 2, 2], "{requests:?}");
    assert!(last_text(&requests[2]).contains(ALONE));
    assert_eq!(
        notices(&second),
        [vec![listed(&other)]],
        "a pessoa vê a cada turno"
    );
    assert_eq!(notices(&third), Vec::<Vec<CheckoutThread>>::new());
    assert_eq!(notices(&fourth), Vec::<Vec<CheckoutThread>>::new());
    let system: Vec<_> = requests.iter().map(system_text).collect();
    assert!(
        system.windows(2).all(|pair| pair[0] == pair[1]),
        "{system:?}"
    );
    for pair in requests.windows(2) {
        let (before, after) = (without_cache(&pair[0]), without_cache(&pair[1]));
        assert_eq!(
            after[..before.len()],
            before[..],
            "o prefixo do cache fica igual"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_joins_or_leaves_in_the_middle_of_the_turn_is_noticed_at_the_next_round() {
    let scene = Scene::new().await;
    let release = Arc::new(Notify::new());
    scene.server.reply(reading("toolu_1", "Lendo", &release));
    scene.server.reply(reading("toolu_2", "Relendo", &release));
    scene.server.reply(done());

    let mut handle = scene.start("Oi").await;
    let mut events = Vec::new();
    events.push(next(&mut handle).await.unwrap());
    let (other, turn) = scene.working(Some("chegou"));
    release.notify_one();
    loop {
        let event = next(&mut handle).await.unwrap();
        let second = matches!(&event, TurnEvent::Text { text, .. } if text == "Relendo");
        events.push(event);
        if second {
            break;
        }
    }
    scene.stop(&other, &turn);
    release.notify_one();
    let (rest, _) = finish(handle).await;
    events.extend(rest);

    assert_eq!(notices(&events), [vec![listed(&other)], Vec::new()]);
    let requests = scene.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(blocks(&requests[0]), 0, "sozinho desde o começo, nada vai");
    assert!(last_text(&requests[1]).contains("\\\"chegou\\\""));
    assert!(last_text(&requests[2]).contains(ALONE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_whose_reservation_expired_leaves_the_notice() {
    let scene = Scene::new().await;
    let (other, _) = scene.working(Some("morta"));
    scene.server.reply(done());
    scene.server.reply(done());

    let first = scene.start("Oi").await;
    let thread = first.thread();
    let (events, _) = finish(first).await;
    scene.env.clock.advance(30_001);
    let later = scene.again(thread, "de novo").await;

    assert_eq!(notices(&events), [vec![listed(&other)]]);
    assert_eq!(notices(&later), Vec::<Vec<CheckoutThread>>::new());
    assert!(last_text(&scene.requests()[1]).contains(ALONE));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_block_comes_back_on_the_first_round_after_a_native_compaction() {
    let scene = Scene::new().await;
    scene.working(Some("outra"));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &tool_use_block(1, "toolu_1", "read_file", &json!({ "path": "a.txt" }))
            + &message_end("tool_use", 5),
    ));
    scene.server.reply(done());

    finish(scene.start("Oi").await).await;

    let requests = scene.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(blocks(&requests[0]), 1);
    assert_eq!(
        blocks(&requests[1]),
        1,
        "o marcador tirou o bloco do contexto e ele volta: {}",
        requests[1]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_turn_carries_the_block_in_the_text_that_opens_it() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let scene = Scene::around(server, env).await;
    let (other, _) = scene.working(Some("outra"));

    let handle = scene
        .env
        .runtime
        .start_thread(
            scene.checkout,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let (events, _) = finish(handle).await;

    assert_eq!(notices(&events), [vec![listed(&other)]]);
    let prompt = fake.params("session/prompt")[0]["prompt"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(prompt.starts_with("Oi\n\n<checkout-threads>\n"), "{prompt}");
    assert!(prompt.contains("\"outra\""), "{prompt}");
}
