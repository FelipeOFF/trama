//! O hook `prompt` pela API do runtime (I03, I16 do grill do M4b, H19 do M4): o hook pede a decisão
//! ao modelo do hook, ou ao da thread, ou ao padrão num provider sem pedido auxiliar, e a resposta
//! vale como a decisão de um `command` no evento. O modelo é o provider roteirizado.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::{Env, Piece, Reply, TestServer, chat, finish, tool_use_block};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{HookEvent, HookNotice, HookNoticeKind, StopReason, TurnState};
use trama_hooks::PROMPT_SYSTEM;
use trama_runtime::{Prompt, RuntimeError, TurnEvent, TurnOutcome};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A resposta do modelo de um hook `prompt`.
fn verdict(decision: &Value) -> Reply {
    answer(&decision.to_string())
}

/// Grava as settings da instância.
fn settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// Um bloco `hooks` com um grupo do evento, com o matcher e os hooks.
fn hooks(event: HookEvent, matcher: &str, handlers: &[Value]) -> Value {
    json!({ event.as_str(): [{ "matcher": matcher, "hooks": handlers }] })
}

/// Os requests que o servidor recebeu, em JSON: os dos hooks `prompt`, pelo system prompt deles,
/// ou os do turno.
fn requests(server: &TestServer, of_hooks: bool) -> Vec<Value> {
    server
        .requests()
        .iter()
        .map(common::Recorded::json)
        .filter(|request| (request["system"] == PROMPT_SYSTEM) == of_hooks)
        .collect()
}

/// O texto que o hook mandou ao modelo.
fn asked(request: &Value) -> &str {
    request["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap()
}

/// Os textos de todas as mensagens do request.
fn texts(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect()
}

/// Os avisos de hook que saíram em eventos.
fn notices(events: &[TurnEvent]) -> Vec<&HookNotice> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) => Some(notice),
            _ => None,
        })
        .collect()
}

fn assert_closed(outcome: &TurnOutcome, stop: StopReason) {
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed { stop },
        "{outcome:?}"
    );
}

/// A Anthropic do servidor lista também o `claude-haiku-5`.
fn with_haiku(server: &TestServer) {
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-5", 1_024),
        ]),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_prompt_hook_that_says_no_continues_the_turn_and_asks_the_model_of_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let stop = json!({ "type": "prompt", "prompt": "Os testes passaram? $ARGUMENTS" });
    settings(
        &env,
        &json!({ "hooks": hooks(HookEvent::Stop, "", &[stop]) }),
    );
    server.reply(answer("Pronto."));
    server.reply(verdict(&json!({
        "ok": false,
        "reason": "Rode os testes antes de parar."
    })));
    server.reply(answer("Os testes passaram."));
    server.reply(verdict(&json!({ "ok": true })));

    let (events, outcome) = finish(env.start("Corrija o bug").await).await;

    assert_closed(&outcome, StopReason::EndTurn);
    let asked_hooks = requests(&server, true);
    assert_eq!(
        asked_hooks.len(),
        2,
        "o Stop dispara de novo depois de continuar"
    );
    assert_eq!(asked_hooks[0]["model"], "claude-opus-5-5");
    assert!(asked_hooks[0].get("tools").is_none(), "{}", asked_hooks[0]);
    let input = asked(&asked_hooks[0])
        .strip_prefix("Os testes passaram? ")
        .unwrap();
    let input: Value = serde_json::from_str(input).unwrap();
    assert_eq!(input["hook_event_name"], "Stop");
    assert_eq!(input["last_assistant_message"], "Pronto.");
    assert_eq!(input["stop_hook_active"], false);
    let turn = requests(&server, false);
    assert_eq!(turn.len(), 2);
    assert!(
        texts(&turn[1]).contains(&"Stop hook feedback:\nRode os testes antes de parar.".to_owned()),
        "{:?}",
        texts(&turn[1])
    );
    let blocked: Vec<(&str, &str)> = notices(&events)
        .into_iter()
        .filter(|notice| notice.kind == HookNoticeKind::Blocked)
        .map(|notice| (notice.hook.as_str(), notice.text.as_str()))
        .collect();
    assert_eq!(
        blocked,
        [(
            "Os testes passaram? $ARGUMENTS",
            "Rode os testes antes de parar."
        )]
    );
}

/// Começa um turno em que o modelo pede o `terminal` com o comando e depois responde `then`.
fn script_terminal(server: &TestServer, command: &str) {
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": command }))
            + &message_end("tool_use", 5),
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pre_tool_use_prompt_hook_denies_the_tool_in_the_model_of_the_hook() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    with_haiku(&server);
    fs::create_dir(env.project().join("alvo")).unwrap();
    let deny = json!({
        "type": "prompt",
        "prompt": "Negue o que apaga arquivos: $ARGUMENTS",
        "model": "claude-haiku-5",
        "continueOnBlock": true,
    });
    settings(
        &env,
        &json!({ "hooks": hooks(HookEvent::PreToolUse, "Bash", &[deny]) }),
    );
    script_terminal(&server, "rm -rf alvo");
    server.reply(verdict(
        &json!({ "ok": false, "reason": "o rm apaga o alvo" }),
    ));
    server.reply(answer("Não apaguei."));

    let (_, outcome) = finish(env.start("Apague o alvo").await).await;

    assert_closed(&outcome, StopReason::EndTurn);
    assert!(env.project().join("alvo").exists(), "a tool negada rodou");
    let asked_hooks = requests(&server, true);
    assert_eq!(asked_hooks.len(), 1);
    assert_eq!(asked_hooks[0]["model"], "claude-haiku-5");
    let input = asked(&asked_hooks[0])
        .strip_prefix("Negue o que apaga arquivos: ")
        .unwrap();
    let input: Value = serde_json::from_str(input).unwrap();
    assert_eq!(input["tool_name"], "Bash");
    assert_eq!(input["tool_input"]["command"], "rm -rf alvo");
    let turn = requests(&server, false);
    let result = turn[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result")
        .unwrap();
    assert_eq!(result["is_error"], true);
    assert_eq!(
        result["content"],
        "A PreToolUse hook denied this tool call, so it did not run.\nReason: o rm apaga o alvo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_continue_on_block_a_denied_tool_ends_the_turn() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let deny = json!({ "type": "prompt", "prompt": "Negue tudo." });
    settings(
        &env,
        &json!({ "hooks": hooks(HookEvent::PreToolUse, "Bash", &[deny]) }),
    );
    script_terminal(&server, "ls");
    server.reply(verdict(&json!({ "ok": false, "reason": "nada roda hoje" })));

    let (events, outcome) = finish(env.start("Liste").await).await;

    assert_closed(&outcome, StopReason::ToolUse);
    assert_eq!(
        requests(&server, false).len(),
        1,
        "o turno não pede outra rodada"
    );
    let kinds: Vec<(HookNoticeKind, &str)> = notices(&events)
        .into_iter()
        .map(|notice| (notice.kind, notice.text.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (HookNoticeKind::Stopped, "nada roda hoje"),
            (HookNoticeKind::Blocked, "nada roda hoje"),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_provider_thread_asks_the_hook_in_the_default_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let stop = json!({ "type": "prompt", "prompt": "Pode parar?" });
    settings(
        &env,
        &json!({
            "providers": { "local": {
                "api": "chat_completions",
                "base_url": format!("{}/local", server.base_url()),
            } },
            "hooks": hooks(HookEvent::Stop, "", &[stop]),
        }),
    );
    server.reply(Reply::json(
        200,
        json!({ "data": [{ "id": "modelo-local" }] }),
    ));
    server.reply(Reply::sse(
        chat::role()
            + &chat::content("Oi")
            + &chat::finish("stop")
            + &chat::usage_chunk(3, 0, 1)
            + &chat::done(),
    ));
    server.reply(verdict(&json!({ "ok": true })));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model("local/modelo-local".parse().unwrap());

    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_closed(&outcome, StopReason::EndTurn);
    let recorded = server.requests();
    let hook = recorded.last().unwrap();
    assert_eq!(hook.path, "/v1/messages");
    assert_eq!(hook.json()["system"], PROMPT_SYSTEM);
    assert_eq!(hook.json()["model"], "claude-opus-5-5");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_not_the_json_or_a_failed_request_lets_the_turn_end() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let stops = [
        json!({ "type": "prompt", "prompt": "Pode parar?" }),
        json!({ "type": "prompt", "prompt": "Pode mesmo?" }),
    ];
    settings(
        &env,
        &json!({ "hooks": hooks(HookEvent::Stop, "", &stops) }),
    );
    server.reply(answer("Pronto."));
    server.reply(answer("Acho que sim."));
    // Um 400 o provider não repete.
    server.reply(Reply::json(
        400,
        json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "recusado" } }),
    ));

    let (events, outcome) = finish(env.start("Corrija").await).await;

    assert_closed(&outcome, StopReason::EndTurn);
    assert_eq!(
        requests(&server, false).len(),
        1,
        "nenhum hook continuou o turno"
    );
    let mut failed: Vec<&str> = notices(&events)
        .into_iter()
        .map(|notice| {
            assert_eq!(notice.kind, HookNoticeKind::Failed, "{notice:?}");
            notice.text.as_str()
        })
        .collect();
    failed.sort_unstable();
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed[0].starts_with("API Error: 400"), "{failed:?}");
    assert_eq!(
        failed[1],
        "o modelo não respondeu com o JSON {\"ok\": …, \"reason\": …}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_does_not_answer_within_the_timeout_lets_the_turn_end() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let stop = json!({ "type": "prompt", "prompt": "Pode parar?", "timeout": 0.5 });
    settings(
        &env,
        &json!({ "hooks": hooks(HookEvent::Stop, "", &[stop]) }),
    );
    server.reply(answer("Pronto."));
    // O teste nunca libera a resposta: só o prazo do hook termina a espera.
    let never = Arc::new(Notify::new());
    let mut held = verdict(&json!({ "ok": false, "reason": "tarde demais" }));
    held.body.insert(0, Piece::Wait(Arc::clone(&never)));
    server.reply(held);

    let (events, outcome) = finish(env.start("Corrija").await).await;

    assert_closed(&outcome, StopReason::EndTurn);
    let failed: Vec<(HookNoticeKind, &str)> = notices(&events)
        .into_iter()
        .map(|notice| (notice.kind, notice.text.as_str()))
        .collect();
    assert_eq!(
        failed,
        [(HookNoticeKind::Failed, "passou de 0.5 s e foi cancelado")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_prompt_submit_prompt_hook_refuses_the_prompt_in_the_model_it_asks_for() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    with_haiku(&server);
    let guard = json!({ "type": "prompt", "prompt": "Recuse prompts com senha." });
    settings(
        &env,
        &json!({ "hooks": hooks(HookEvent::UserPromptSubmit, "", &[guard]) }),
    );
    server.reply(verdict(
        &json!({ "ok": false, "reason": "o prompt tem uma senha" }),
    ));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Minha senha é hunter2")
        .with_model("anthropic/claude-haiku-5".parse().unwrap());

    let refused = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, RuntimeError::PromptBlocked { reason } if reason == "o prompt tem uma senha"),
        "{refused:?}"
    );
    let asked_hooks = requests(&server, true);
    assert_eq!(asked_hooks.len(), 1);
    assert_eq!(asked_hooks[0]["model"], "claude-haiku-5");
    assert!(asked(&asked_hooks[0]).contains("Minha senha é hunter2"));
    assert!(requests(&server, false).is_empty(), "nada foi ao turno");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_model_or_no_model_that_takes_the_request_fails_the_hook_without_blocking() {
    let server = TestServer::start().await;
    // Só a chave da TypeSafe, a do Jev: nenhum provider com credencial aceita o pedido.
    let env = Env::with(&server, |options| {
        options.with_env(|name| (name == "TYPESAFE_API_KEY").then(|| "ts-chave".to_owned()))
    })
    .await;
    let stops = [
        json!({ "type": "prompt", "prompt": "Pode parar?", "model": "anthropic/claude[effort=nada]" }),
        json!({ "type": "prompt", "prompt": "Pode mesmo?" }),
    ];
    settings(
        &env,
        &json!({
            "providers": { "local": {
                "api": "chat_completions",
                "base_url": format!("{}/local", server.base_url()),
            } },
            "hooks": hooks(HookEvent::Stop, "", &stops),
        }),
    );
    server.reply(Reply::json(
        200,
        json!({ "data": [{ "id": "modelo-local" }] }),
    ));
    server.reply(Reply::sse(
        chat::role()
            + &chat::content("Oi")
            + &chat::finish("stop")
            + &chat::usage_chunk(3, 0, 1)
            + &chat::done(),
    ));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model("local/modelo-local".parse().unwrap());

    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let (events, outcome) = finish(handle).await;

    assert_closed(&outcome, StopReason::EndTurn);
    assert_eq!(server.requests().len(), 2, "nenhum pedido de hook saiu");
    let failed: Vec<(&str, &str)> = notices(&events)
        .into_iter()
        .map(|notice| {
            assert_eq!(notice.kind, HookNoticeKind::Failed, "{notice:?}");
            (notice.hook.as_str(), notice.text.as_str())
        })
        .collect();
    assert_eq!(
        failed,
        [
            (
                "Pode parar?",
                "o `model` do hook não vale: o esforço `nada` não existe: use minimal, low, \
                 medium, high, xhigh ou max"
            ),
            (
                "Pode mesmo?",
                "nenhum modelo pode responder ao hook: o da thread não ficou pronto ou não aceita \
                 pedido auxiliar, e nenhum provider com credencial aceita"
            ),
        ]
    );
}
