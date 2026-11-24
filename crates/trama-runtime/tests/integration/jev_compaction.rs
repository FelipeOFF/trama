//! O fast-jev-compaction como método da compactação da thread pela API do runtime (H25 a H27):
//! as settings escolhem o Jev e os parâmetros dele, a chave vem do ambiente ou das credenciais, o
//! marcador guarda as calls removidas e truncadas, e o método da referência vale quando o Jev não
//! compacta. O System One é um servidor local; a `TypeSafe` nunca é chamada.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::{
    Ending, Env, KEY, PATIENCE, Piece, Recorded, Reply, TestServer, finish, text_blocks,
    tool_use_block,
};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use trama_core::{
    CompactionContent, CompactionMethod, RemovedCall, StopReason, ThreadId, TruncatedCall,
    TurnState,
};
use trama_runtime::auth::{Auth, ProviderId};
use trama_runtime::{
    Instance, Options, Prompt, RuntimeError, SettingsError, TurnEvent, TurnHandle, TurnOutcome,
};

/// Um modelo da Anthropic com a compactação nativa.
const NATIVE: &str = "claude-sonnet-5-5";

/// Um modelo da Anthropic sem a compactação nativa: a referência nele é o resumo.
const WITHOUT_NATIVE: &str = "claude-haiku-4-5";

/// A janela dos dois modelos: o gatilho fica em 50 mil tokens, uns 200 KB de request, e a janela
/// útil em 70 mil. As três rodadas de leitura passam do gatilho e cabem na janela.
const WINDOW: u64 = 70_000;

/// O gatilho da compactação nesta janela.
const TRIGGER: u64 = 50_000;

/// A chave da `TypeSafe` no ambiente da instância de teste.
const JEV_KEY: &str = "chave-da-typesafe";

/// O caminho do System One.
const SYSTEM_ONE: &str = "/v1/systemone";

/// O System One falso: um servidor local que responde todo `POST` ao [`SYSTEM_ONE`] com a mesma
/// resposta, trocada pelo teste.
struct SystemOne {
    server: TestServer,
}

impl SystemOne {
    async fn start() -> Self {
        Self {
            server: TestServer::start().await,
        }
    }

    fn url(&self) -> String {
        format!("{}{SYSTEM_ONE}", self.server.base_url())
    }

    /// Responde com estas probabilidades `noul`.
    fn answer(&self, answers: Value) {
        self.reply(Reply::json(
            200,
            json!({ "answers": answers, "model": "jev-latest" }),
        ));
    }

    fn reply(&self, reply: Reply) {
        self.server.always("POST", SYSTEM_ONE, reply);
    }

    fn requests(&self) -> Vec<Recorded> {
        self.server.fixed_requests()
    }
}

/// As respostas `noul` sobre as calls `t1` a `t{calls}`: as de `dropped` saem com o resultado, as
/// de `truncated` ficam com o resultado truncado e as outras ficam inteiras.
fn answers(calls: usize, dropped: &[usize], truncated: &[usize]) -> Value {
    let mut answers = Map::new();
    for n in 1..=calls {
        let (call, result) = if dropped.contains(&n) {
            (0.1, 0.1)
        } else if truncated.contains(&n) {
            (0.9, 0.1)
        } else {
            (0.9, 0.9)
        };
        answers.insert(format!("call_t{n}"), json!({ "noul": call }));
        answers.insert(format!("result_t{n}"), json!({ "noul": result }));
    }
    Value::Object(answers)
}

/// Uma instância de teste com a Anthropic no servidor local, os dois modelos na listagem e, quando
/// dada, a chave da `TypeSafe` no ambiente.
async fn env(server: &TestServer, typesafe: Option<&str>) -> Env {
    let base_url = server.base_url();
    let typesafe = typesafe.map(str::to_owned);
    let env = Env::with(server, move |options| {
        options.with_env(move |name| match name {
            "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            "TYPESAFE_API_KEY" => typesafe.clone(),
            _ => None,
        })
    })
    .await;
    let mut native = listed(NATIVE, 32_000);
    native["max_input_tokens"] = json!(WINDOW);
    let mut without = listed(WITHOUT_NATIVE, 32_000);
    without["max_input_tokens"] = json!(WINDOW);
    server.always("GET", "/v1/models", listing(vec![native, without]));
    env
}

/// Liga o Jev nas settings da instância, apontado para o System One falso, com estes parâmetros.
fn use_jev(env: &Env, system_one: &SystemOne, mut parameters: Value) {
    parameters["url"] = json!(system_one.url());
    let settings = json!({ "compaction": { "method": "jev", "jev": parameters } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// Os arquivos de uma rodada de leitura, como `a1` a `a5`.
fn round(letter: char) -> Vec<String> {
    (1..=5).map(|n| format!("{letter}{n}")).collect()
}

/// Grava no projeto os arquivos das rodadas, cada um com 125 linhas de 100 bytes: o `read_file`
/// devolve uns 13 KB por arquivo, menos que uma página.
fn write_files(env: &Env, letters: &[char]) {
    for name in letters.iter().flat_map(|letter| round(*letter)) {
        let line = format!("{name} {}\n", "x".repeat(99 - name.len() - 1));
        fs::write(env.project().join(&name), line.repeat(125)).unwrap();
    }
}

/// O começo da resposta que lê os cinco arquivos da rodada em paralelo, depois de uma frase.
fn read_blocks(letter: char) -> String {
    let mut body = message_start("msg_1", 12) + &text_block(0, &[&format!("Vou ler {letter}.")]);
    for (index, file) in round(letter).iter().enumerate() {
        body += &tool_use_block(
            index + 1,
            &format!("toolu_{file}"),
            "read_file",
            &json!({ "path": file }),
        );
    }
    body
}

/// A resposta que lê os cinco arquivos da rodada em paralelo, depois de uma frase.
fn reads(letter: char) -> Reply {
    Reply::sse(read_blocks(letter) + &message_end("tool_use", 9))
}

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// Põe no roteiro as três rodadas que leem `a`, `b` e `c`.
fn script_reads(server: &TestServer, env: &Env) {
    write_files(env, &['a', 'b', 'c']);
    for letter in ['a', 'b', 'c'] {
        server.reply(reads(letter));
    }
}

/// Abre a thread no modelo com o prompt.
async fn start(env: &Env, model: &str) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt =
        Prompt::text("Leia os arquivos").with_model(format!("anthropic/{model}").parse().unwrap());
    env.runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap()
}

/// Abre a thread no modelo e espera o turno terminar.
async fn run(env: &Env, model: &str) -> (ThreadId, Vec<TurnEvent>, TurnOutcome) {
    let handle = start(env, model).await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;
    (thread, events, outcome)
}

fn assert_completed(outcome: &TurnOutcome) {
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        },
        "{outcome:?}"
    );
}

/// Os métodos das compactações que os eventos do turno avisaram.
fn compactions(events: &[TurnEvent]) -> Vec<CompactionMethod> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Compacted { method } => Some(*method),
            _ => None,
        })
        .collect()
}

/// Por que o Jev não compactou, em cada vez que ele caiu para o método da referência.
fn fallbacks(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::JevFallback { message } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// Os ids das tool calls que o request leva, em ordem.
fn tool_ids(request: &Recorded) -> Vec<String> {
    common::without_checkout_path(&request.json())["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().unwrap().clone())
        .filter(|block| block["type"] == "tool_use")
        .map(|block| block["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Os ids das calls das rodadas, como `toolu_a1`.
fn ids(letters: &[char]) -> Vec<String> {
    letters
        .iter()
        .flat_map(|letter| round(*letter))
        .map(|file| format!("toolu_{file}"))
        .collect()
}

/// O conteúdo do resultado da call no request.
fn result_in(request: &Recorded, id: &str) -> String {
    common::without_checkout_path(&request.json())["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().unwrap().clone())
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .map(|block| block["content"].as_str().unwrap().to_owned())
        .unwrap()
}

/// O gatilho que o request pede à compactação nativa, se pede.
fn native_trigger(request: &Recorded) -> Option<u64> {
    request.json()["context_management"]["edits"][0]["trigger"]["value"].as_u64()
}

fn removed(files: &[&str]) -> Vec<RemovedCall> {
    files
        .iter()
        .map(|file| RemovedCall {
            tool_use_id: format!("toolu_{file}"),
            tool: "read_file".to_owned(),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_jev_the_thread_loses_the_calls_it_removed_and_keeps_the_rest_literal() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(
        &env,
        &system_one,
        json!({ "model": "jev-teste", "preserve_recent_messages": 2, "truncate_head_chars": 100 }),
    );
    system_one.answer(answers(10, &[1, 2, 3, 4], &[5]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    let asked = system_one.requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].header("authorization"),
        Some(format!("Bearer {JEV_KEY}").as_str())
    );
    let body = asked[0].json();
    assert_eq!(body["model"], "jev-teste");
    let mut questions: Vec<String> = body["questions"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    questions.sort();
    let mut expected: Vec<String> = (1..=10)
        .flat_map(|n| [format!("call_t{n}"), format!("result_t{n}")])
        .collect();
    expected.sort();
    assert_eq!(questions, expected, "as calls de c, recentes, ficam fixas");
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    let full = result_in(&requests[2], "toolu_a5");
    let truncated = format!(
        "{}\n[fast-jev-compaction truncated {} chars of this tool result; re-run the tool if needed]",
        &full[..100],
        full.len() - 100
    );
    let compacted = &requests[3];
    let mut kept = ids(&['a', 'b', 'c']);
    kept.drain(..4);
    assert_eq!(tool_ids(compacted), kept);
    assert_eq!(result_in(compacted, "toolu_a5"), truncated);
    assert_eq!(
        result_in(compacted, "toolu_b1"),
        result_in(&requests[2], "toolu_b1")
    );
    assert_eq!(
        native_trigger(compacted),
        None,
        "o Jev vale no lugar da compactação nativa"
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let record = &transcript.turns[0];
    assert_eq!(
        common::conversation(&record.messages).len(),
        8,
        "o transcript guardado fica inteiro"
    );
    assert_eq!(record.compactions.len(), 1);
    assert_eq!(
        record.compactions[0].through,
        common::conversation(&record.messages)[6].id
    );
    assert_eq!(
        record.compactions[0].content,
        CompactionContent::Jev {
            removed: removed(&["a1", "a2", "a3", "a4"]),
            truncated: vec![TruncatedCall {
                tool_use_id: "toolu_a5".to_owned(),
                tool: "read_file".to_owned(),
                content: truncated,
            }],
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_that_enters_the_turn_stays_literal_after_the_jev_marker() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, json!({ "preserve_recent_messages": 2 }));
    system_one.answer(answers(10, &[1, 2, 3, 4], &[5]));
    write_files(&env, &['a', 'b', 'c']);
    let release = Arc::new(Notify::new());
    server.reply(reads('a'));
    server.reply(reads('b'));
    server.reply(
        Reply::sse(read_blocks('c'))
            .then(Piece::Wait(Arc::clone(&release)))
            .then(Piece::Bytes(message_end("tool_use", 9).into_bytes())),
    );
    server.reply(answer("Li tudo."));
    let handle = start(&env, NATIVE).await;
    let thread = handle.thread();
    tokio::time::timeout(PATIENCE, async {
        while server.requests().len() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a terceira rodada não começou a tempo");
    let other = env.other_runtime(&server, |options| options).await;
    other
        .prompt_thread(thread, Prompt::text("E resuma no fim"))
        .await
        .unwrap()
        .queued()
        .unwrap();

    release.notify_one();
    let (events, outcome) = finish(handle).await;

    assert_completed(&outcome);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::QueueRead { .. }))
    );
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    assert_eq!(system_one.requests().len(), 1);
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    let compacted = &requests[3];
    let mut kept = ids(&['a', 'b', 'c']);
    kept.drain(..4);
    assert_eq!(tool_ids(compacted), kept);
    assert!(result_in(compacted, "toolu_a5").contains("[fast-jev-compaction truncated"));
    let messages = common::without_checkout_path(&compacted.json())["messages"]
        .as_array()
        .unwrap()
        .clone();
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"][0]["text"], "E resuma no fim");
    let db = env.other_connection();
    assert!(db.queue(thread).unwrap().is_empty());
    let transcript = db.load_transcript(thread).unwrap();
    let record = &transcript.turns[0];
    assert_eq!(common::conversation(&record.messages).len(), 9);
    assert_eq!(
        common::conversation(&record.messages)[7].content,
        text_blocks("E resuma no fim")
    );
    assert_eq!(record.compactions.len(), 1);
    assert_eq!(
        record.compactions[0].through,
        common::conversation(&record.messages)[6].id,
        "a mensagem da fila fica literal depois do marcador, como o prompt do turno"
    );
    assert_eq!(
        record.compactions[0].content,
        CompactionContent::Jev {
            removed: removed(&["a1", "a2", "a3", "a4"]),
            truncated: vec![TruncatedCall {
                tool_use_id: "toolu_a5".to_owned(),
                tool: "read_file".to_owned(),
                content: result_in(compacted, "toolu_a5"),
            }],
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_turn_starts_from_the_jev_marker_and_a_new_compaction_stacks_on_it() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, json!({ "preserve_recent_messages": 2 }));
    system_one.answer(answers(10, &[1, 2, 3, 4], &[5]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));
    let (thread, _, outcome) = run(&env, NATIVE).await;
    assert_completed(&outcome);
    write_files(&env, &['d']);
    server.reply(reads('d'));
    server.reply(answer("Pronto."));
    // Na segunda compactação, a5 é t1, as de b são t2 a t6, as de c, t7 a t11, e as de d ficam fixas.
    system_one.answer(answers(11, &[2, 3, 4, 5, 6], &[]));

    let (events, outcome) = finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Continue"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    assert_eq!(system_one.requests().len(), 2);
    let requests = server.requests();
    let mut after_first = ids(&['a', 'b', 'c']);
    after_first.drain(..4);
    assert_eq!(tool_ids(&requests[4]), after_first);
    assert!(result_in(&requests[4], "toolu_a5").contains("[fast-jev-compaction truncated"));
    let mut after_second = vec!["toolu_a5".to_owned()];
    after_second.extend(ids(&['c', 'd']));
    assert_eq!(tool_ids(&requests[5]), after_second);
    assert!(result_in(&requests[5], "toolu_a5").contains("[fast-jev-compaction truncated"));
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        transcript.turns[1].compactions[0].content,
        CompactionContent::Jev {
            removed: removed(&["b1", "b2", "b3", "b4", "b5"]),
            truncated: Vec::new(),
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_keep_threshold_of_the_settings_decides_what_stays() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(
        &env,
        &system_one,
        json!({ "preserve_recent_messages": 2, "keep_threshold": 0.95 }),
    );
    system_one.answer(answers(10, &[], &[]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    assert_eq!(tool_ids(&server.requests()[3]), ids(&['c']));
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let CompactionContent::Jev { removed, truncated } = &transcript.turns[0].compactions[0].content
    else {
        panic!("a compactação não foi do Jev");
    };
    assert_eq!(removed.len(), 10);
    assert!(truncated.is_empty());
}

/// Roda as três rodadas de leitura com o Jev ligado nestes parâmetros e o System One respondendo
/// `reply`, no modelo com a compactação nativa, que vale quando o Jev não compacta.
async fn falls_back_to_native(
    parameters: Value,
    reply: Reply,
) -> (Vec<TurnEvent>, TestServer, SystemOne) {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, parameters);
    system_one.reply(reply);
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert!(compactions(&events).is_empty(), "{events:?}");
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(tool_ids(&requests[3]), ids(&['a', 'b', 'c']));
    assert_eq!(
        native_trigger(&requests[3]),
        Some(TRIGGER),
        "a referência é a compactação nativa"
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[0].compactions.is_empty());
    (events, server, system_one)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_jev_falls_back_to_the_native_compaction() {
    let (events, _, system_one) = falls_back_to_native(
        json!({ "preserve_recent_messages": 2 }),
        Reply::text(500, "indisponível"),
    )
    .await;

    assert_eq!(system_one.requests().len(), 1);
    let [message] = fallbacks(&events).try_into().unwrap();
    assert!(
        message.contains("500") && message.contains("indisponível"),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reduction_below_a_quarter_falls_back_to_the_native_compaction() {
    let (events, _, system_one) = falls_back_to_native(
        json!({ "preserve_recent_messages": 2 }),
        Reply::json(200, json!({ "answers": answers(10, &[1], &[]) })),
    )
    .await;

    assert_eq!(system_one.requests().len(), 1);
    let [message] = fallbacks(&events).try_into().unwrap();
    assert!(message.contains("25%"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jev_that_does_not_answer_within_the_timeout_falls_back_to_the_reference_method() {
    let (events, _, system_one) = falls_back_to_native(
        json!({ "preserve_recent_messages": 2, "timeout_secs": 0.2 }),
        Reply::json(200, json!({ "answers": {} })).ending(Ending::Hang),
    )
    .await;

    assert_eq!(system_one.requests().len(), 1);
    let [message] = fallbacks(&events).try_into().unwrap();
    assert!(message.contains("não respondeu"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zero_timeout_lets_the_jev_answer_without_a_deadline() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(
        &env,
        &system_one,
        json!({ "preserve_recent_messages": 2, "timeout_secs": 0 }),
    );
    system_one.answer(answers(10, &[1, 2, 3, 4], &[]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (_, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    assert_eq!(system_one.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_that_does_not_fit_the_limits_of_the_settings_falls_back_without_asking_the_jev() {
    let cases = [
        (
            json!({ "preserve_recent_messages": 2, "max_state_tokens": 10 }),
            "não cabe",
        ),
        (
            json!({ "preserve_recent_messages": 2, "max_request_tokens": 10 }),
            "espaço para as perguntas",
        ),
    ];
    for (parameters, reason) in cases {
        let (events, _, system_one) = falls_back_to_native(
            parameters,
            Reply::json(
                200,
                json!({ "answers": answers(10, &[1, 2, 3, 4, 5], &[]) }),
            ),
        )
        .await;

        assert!(system_one.requests().is_empty());
        let [message] = fallbacks(&events).try_into().unwrap();
        assert!(message.contains(reason), "{message}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_typesafe_key_a_provider_without_native_compaction_gets_the_summary() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, None).await;
    use_jev(&env, &system_one, json!({ "preserve_recent_messages": 2 }));
    system_one.answer(answers(10, &[1, 2, 3, 4, 5], &[]));
    script_reads(&server, &env);
    server.reply(answer("<summary>Resumo das leituras.</summary>"));
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, WITHOUT_NATIVE).await;

    assert_completed(&outcome);
    assert!(system_one.requests().is_empty());
    let [message] = fallbacks(&events).try_into().unwrap();
    assert!(message.contains("TYPESAFE_API_KEY"), "{message}");
    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let requests = server.requests();
    assert_eq!(requests.len(), 5);
    assert!(
        tool_ids(&requests[4]).is_empty(),
        "o resumo troca as leituras"
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        transcript.turns[0].compactions[0].content,
        CompactionContent::Summary {
            text: "Resumo das leituras.".to_owned()
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_key_stored_by_login_goes_to_the_system_one() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, None).await;
    let options = Options::default()
        .with_key_source(env.keys.clone())
        .with_env(|_| None);
    Auth::new(Instance::at(env.instance()), &options)
        .store_key(&ProviderId::TypeSafe, "chave-guardada")
        .await
        .unwrap();
    use_jev(&env, &system_one, json!({ "preserve_recent_messages": 2 }));
    system_one.answer(answers(10, &[1, 2, 3, 4, 5], &[]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (_, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    assert_eq!(
        system_one.requests()[0].header("authorization"),
        Some("Bearer chave-guardada")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn credentials_that_cannot_be_read_fall_back_with_the_reason() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, None).await;
    fs::write(
        env.instance().join("credentials.enc"),
        "não é um arquivo cifrado",
    )
    .unwrap();
    use_jev(&env, &system_one, json!({ "preserve_recent_messages": 2 }));
    system_one.answer(answers(10, &[1, 2, 3, 4, 5], &[]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (_, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert!(compactions(&events).is_empty());
    assert!(system_one.requests().is_empty());
    let [message] = fallbacks(&events).try_into().unwrap();
    assert!(
        message.starts_with("não foi possível ler a chave da TypeSafe: "),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_turn_while_the_jev_answers_cancels_it_without_a_marker() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, json!({ "preserve_recent_messages": 2 }));
    system_one.reply(Reply::json(200, json!({ "answers": {} })).ending(Ending::Hang));
    script_reads(&server, &env);

    let handle = start(&env, NATIVE).await;
    let thread = handle.thread();
    tokio::time::timeout(PATIENCE, async {
        while system_one.requests().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("o Jev não recebeu o request a tempo");
    handle.cancel();
    let (events, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert!(compactions(&events).is_empty());
    assert!(fallbacks(&events).is_empty());
    assert_eq!(server.requests().len(), 3, "o request da rodada não sai");
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert!(transcript.turns[0].compactions.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_method_or_a_jev_parameter_that_does_not_exist_refuses_the_turn() {
    let cases = [
        (json!({ "method": "resumo" }), "compaction.method"),
        (
            json!({ "method": "jev", "jev": { "keepThreshold": 0.4 } }),
            "compaction.jev",
        ),
    ];
    for (compaction, setting) in cases {
        let server = TestServer::start().await;
        let env = env(&server, Some(JEV_KEY)).await;
        fs::write(
            env.runtime.instance().settings(),
            json!({ "compaction": compaction }).to_string(),
        )
        .unwrap();
        let opened = env.runtime.open_workspace(env.project()).await.unwrap();

        let refused = env
            .runtime
            .start_thread(opened.opened.checkout.id, Prompt::text("Oi"))
            .await
            .unwrap_err();

        assert!(
            matches!(
                &refused,
                RuntimeError::Settings(SettingsError::Invalid { key, .. }) if key == setting
            ),
            "{refused:?}"
        );
    }
}

/// Responde com estas probabilidades `noul` e com o uso que o System One informa.
fn answer_with_usage(system_one: &SystemOne, answers: Value, usage: &Value) {
    system_one.reply(Reply::json(
        200,
        json!({ "answers": answers, "model": "jev-latest", "usage": usage }),
    ));
}

/// Os parâmetros do Jev com o modelo e só as duas mensagens mais novas fixas.
fn recent_two(model: &str) -> Value {
    json!({ "model": model, "preserve_recent_messages": 2, "truncate_head_chars": 100 })
}

/// Os registros de uso da thread com o `purpose` do Jev.
fn jev_records(env: &Env, thread: ThreadId) -> Vec<trama_db::RequestUsage> {
    env.other_connection()
        .request_usage(thread)
        .unwrap()
        .into_iter()
        .filter(|record| record.purpose == trama_core::Purpose::Jev)
        .collect()
}

/// As linhas da tabela diária do Jev.
fn jev_days(env: &Env) -> Vec<trama_db::DailyUsage> {
    env.other_connection()
        .daily_usage()
        .unwrap()
        .into_iter()
        .filter(|row| row.purpose == trama_core::Purpose::Jev)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jev_compaction_records_the_usage_its_reply_brings_outside_the_turn_usage() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, recent_two("jev-teste"));
    answer_with_usage(
        &system_one,
        answers(10, &[1, 2, 3, 4], &[5]),
        &json!({ "input_tokens": 900, "output_tokens": 4 }),
    );
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    let used = trama_core::TokenUsage {
        input: 900,
        output: 4,
        cache_read: 0,
        cache_write: 0,
        cache_write_split: Some(trama_core::CacheWriteSplit::default()),
    };
    let records = jev_records(&env, thread);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(
        (
            record.access_provider.as_str(),
            record.model_provider.as_str(),
            record.model.as_str(),
            record.usage,
            record.pricing_tier,
        ),
        (
            "typesafe",
            "typesafe",
            "jev-teste",
            used,
            trama_core::PricingTier::Standard
        )
    );
    assert_eq!(
        record.round,
        Some(trama_db::RequestRound {
            turn: outcome.turn.id,
            index: 3
        }),
        "o Jev compacta antes do request da quarta rodada"
    );
    let days = jev_days(&env);
    assert_eq!(
        (
            days.len(),
            days[0].request_count,
            days[0].usage,
            days[0].currency.as_str()
        ),
        (1, 1, used, "")
    );
    let conversation: Option<trama_core::TokenUsage> = env
        .other_connection()
        .request_usage(thread)
        .unwrap()
        .into_iter()
        .filter(|record| record.purpose == trama_core::Purpose::Conversation)
        .map(|record| record.usage)
        .reduce(trama_core::TokenUsage::plus);
    assert_eq!(
        outcome.turn.usage, conversation,
        "o uso do Jev fica fora do uso do turno, como antes"
    );
    assert_eq!(env.runtime.usage_gaps(30).await.unwrap().jev_compactions, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jev_reply_without_usage_records_nothing_and_counts_the_compaction_as_without_usage() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, recent_two("jev-latest"));
    system_one.answer(answers(10, &[1, 2, 3, 4], &[5]));
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Jev]);
    assert_eq!(jev_records(&env, thread), []);
    assert_eq!(jev_days(&env), []);
    assert_eq!(env.runtime.usage_gaps(1).await.unwrap().jev_compactions, 1);

    // Dois dias depois, a compactação fica fora do período de um dia e dentro do de três.
    env.clock.advance(2 * 24 * 60 * 60 * 1_000);
    assert_eq!(env.runtime.usage_gaps(1).await.unwrap().jev_compactions, 0);
    assert_eq!(env.runtime.usage_gaps(3).await.unwrap().jev_compactions, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jev_reply_with_usage_that_does_not_compact_still_records_the_paid_request() {
    let server = TestServer::start().await;
    let system_one = SystemOne::start().await;
    let env = env(&server, Some(JEV_KEY)).await;
    use_jev(&env, &system_one, recent_two("jev-teste"));
    // Tudo fica: a redução não chega a 25%, e a referência compacta no lugar do Jev.
    answer_with_usage(
        &system_one,
        answers(10, &[], &[]),
        &json!({ "input_tokens": 900, "output_tokens": 4 }),
    );
    script_reads(&server, &env);
    server.reply(answer("Li tudo."));

    let (thread, events, outcome) = run(&env, NATIVE).await;

    assert_completed(&outcome);
    assert_eq!(fallbacks(&events).len(), 1);
    let records = jev_records(&env, thread);
    assert_eq!(
        records
            .iter()
            .map(|record| (record.usage.input, record.usage.output))
            .collect::<Vec<_>>(),
        [(900, 4)]
    );
    assert_eq!(env.runtime.usage_gaps(1).await.unwrap().jev_compactions, 0);
}
