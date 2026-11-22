//! O hook `prompt` pela API do motor (I03, I16 do grill do M4b;
//! `docs/research/m4b-claude-code-hooks.md` §3.6): o hook manda ao modelo o `prompt` com a
//! entrada no lugar do `$ARGUMENTS`, pela interface de modelo da sessão, e a resposta
//! `{ok, reason, impossible}` vale como a decisão de um `command` no evento, com um modelo falso no
//! lugar do runtime.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Bench, block, hooks_of, tool};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use trama_core::{HookEvent, HookNoticeKind};
use trama_hooks::{Decision, PROMPT_LIMIT, PromptRequest, PromptSource, Refusal, Session};

/// Um modelo falso: guarda cada pedido e responde sempre o mesmo texto, ou a mesma falha.
#[derive(Clone)]
struct FakeModel {
    asked: Arc<Mutex<Vec<PromptRequest>>>,
    answer: Result<String, String>,
}

impl FakeModel {
    fn answering(text: &str) -> Self {
        Self {
            asked: Arc::default(),
            answer: Ok(text.to_owned()),
        }
    }

    fn failing(reason: &str) -> Self {
        Self {
            asked: Arc::default(),
            answer: Err(reason.to_owned()),
        }
    }

    fn source(&self) -> PromptSource {
        let fake = self.clone();
        Arc::new(move |request| {
            fake.asked.lock().unwrap().push(request);
            let answer = fake.answer.clone();
            Box::pin(async move { answer })
        })
    }

    fn asked(&self) -> Vec<PromptRequest> {
        self.asked.lock().unwrap().clone()
    }

    fn session(&self, bench: &Bench) -> Session {
        Session {
            model: Some(self.source()),
            ..bench.session()
        }
    }
}

/// Um handler `prompt` com o texto e campos a mais.
fn prompt(text: &str, extra: &Value) -> Value {
    let mut handler = json!({ "type": "prompt", "prompt": text });
    handler
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    handler
}

#[tokio::test]
async fn the_model_reads_the_prompt_with_the_input_in_place_of_arguments_and_a_refusal_denies() {
    let bench = Bench::new();
    let model = FakeModel::answering(r#"{"ok": false, "reason": "o rm apaga o repositório"}"#);
    let hooks = block(
        HookEvent::PreToolUse,
        Some("Bash"),
        &[prompt(
            "Negue comandos que apagam arquivos: $ARGUMENTS. Custa \\$1.",
            &json!({ "model": "anthropic/claude-haiku-5", "continueOnBlock": true }),
        )],
    );
    let firing = tool(
        HookEvent::PreToolUse,
        "Bash",
        &json!({ "command": "rm -rf ." }),
    );

    let outcome = bench.fire_in(&model.session(&bench), &hooks, &firing).await;

    assert_eq!(
        outcome.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "o rm apaga o repositório".to_owned(),
        })
    );
    assert_eq!(outcome.halt, None, "com o continueOnBlock, o turno segue");
    let asked = model.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].model.as_deref(), Some("anthropic/claude-haiku-5"));
    let (before, rest) = asked[0]
        .prompt
        .split_once(": ")
        .expect("o texto do hook vem antes da entrada");
    assert_eq!(before, "Negue comandos que apagam arquivos");
    let (input, after) = rest.rsplit_once(". Custa ").unwrap();
    assert_eq!(after, "$1.");
    let input: Value = serde_json::from_str(input).unwrap();
    assert_eq!(input["hook_event_name"], "PreToolUse");
    assert_eq!(input["tool_name"], "Bash");
    assert_eq!(input["tool_input"]["command"], "rm -rf .");
    assert!(asked[0].system.contains("\"ok\""), "{}", asked[0].system);
}

/// O que um disparo decidiu, sem os avisos: a recusa, o pedido para parar e os contextos.
type Decided = (Option<(Decision, String)>, Option<String>, Vec<String>);

fn decided(outcome: &trama_hooks::Outcome) -> Decided {
    (
        outcome
            .refusal
            .as_ref()
            .map(|refusal| (refusal.decision, refusal.reason.clone())),
        outcome.halt.clone(),
        outcome.context.clone(),
    )
}

#[tokio::test]
async fn a_refusal_has_the_effect_of_the_claude_code_in_each_event() {
    let deny = |reason: &str| Some((Decision::Deny, reason.to_owned()));
    let no = r#"{"ok": false, "reason": "falta o teste"}"#;
    let impossible = r#"{"ok": false, "reason": "não há testes", "impossible": true}"#;
    let cases: [(HookEvent, bool, &str, Decided); 12] = [
        (
            HookEvent::Stop,
            false,
            no,
            (deny("falta o teste"), None, vec![]),
        ),
        (HookEvent::Stop, false, impossible, (None, None, vec![])),
        (
            HookEvent::Stop,
            false,
            r#"{"ok": true, "reason": "pronto"}"#,
            (None, None, vec![]),
        ),
        (
            HookEvent::PreToolUse,
            false,
            no,
            (
                deny("falta o teste"),
                Some("falta o teste".to_owned()),
                vec![],
            ),
        ),
        (
            HookEvent::PreToolUse,
            true,
            no,
            (deny("falta o teste"), None, vec![]),
        ),
        (
            HookEvent::PostToolUse,
            false,
            no,
            (None, Some("falta o teste".to_owned()), vec![]),
        ),
        (
            HookEvent::PostToolUse,
            true,
            no,
            (None, None, vec!["falta o teste".to_owned()]),
        ),
        (
            HookEvent::PostToolUseFailure,
            false,
            no,
            (None, None, vec!["falta o teste".to_owned()]),
        ),
        (
            HookEvent::PostToolBatch,
            true,
            no,
            (deny("falta o teste"), None, vec![]),
        ),
        (
            HookEvent::UserPromptSubmit,
            false,
            no,
            (deny("falta o teste"), None, vec![]),
        ),
        (
            HookEvent::UserPromptExpansion,
            false,
            no,
            (deny("falta o teste"), None, vec![]),
        ),
        (HookEvent::PermissionDenied, false, no, (None, None, vec![])),
    ];
    for (event, continue_on_block, answer, expected) in cases {
        let bench = Bench::new();
        let model = FakeModel::answering(answer);
        let hooks = block(
            event,
            None,
            &[prompt(
                "Pode?",
                &json!({ "continueOnBlock": continue_on_block }),
            )],
        );
        let firing = tool(event, "Bash", &json!({ "command": "ls" }));

        let outcome = bench.fire_in(&model.session(&bench), &hooks, &firing).await;

        assert_eq!(
            decided(&outcome),
            expected,
            "{event} com continueOnBlock {continue_on_block} e {answer}"
        );
        assert_eq!(model.asked().len(), 1, "{event}");
    }
}

#[tokio::test]
async fn an_impossible_condition_lets_the_stop_end_and_tells_the_person_why() {
    let bench = Bench::new();
    let model =
        FakeModel::answering(r#"{"ok": false, "reason": "não há testes", "impossible": true}"#);
    let hooks = block(
        HookEvent::Stop,
        None,
        &[prompt("Os testes passam?", &json!({}))],
    );

    let outcome = bench
        .fire_in(
            &model.session(&bench),
            &hooks,
            &common::firing(HookEvent::Stop, None),
        )
        .await;

    assert_eq!(outcome.refusal, None);
    assert_eq!(
        common::notices(&outcome),
        [(HookNoticeKind::Message, "não há testes".to_owned())]
    );
}

#[tokio::test]
async fn without_the_placeholder_the_input_goes_at_the_end() {
    let bench = Bench::new();
    let model = FakeModel::answering(r#"{"ok": true}"#);
    let hooks = block(
        HookEvent::Stop,
        None,
        &[prompt("Pode parar? Custa \\$ARGUMENTS.", &json!({}))],
    );

    let outcome = bench
        .fire_in(
            &model.session(&bench),
            &hooks,
            &common::firing(HookEvent::Stop, None),
        )
        .await;

    assert_eq!(outcome, trama_hooks::Outcome::default());
    let asked = model.asked();
    let (text, input) = asked[0].prompt.split_once("\n\n").unwrap();
    assert_eq!(text, "Pode parar? Custa $ARGUMENTS.");
    let input: Value = serde_json::from_str(input).unwrap();
    assert_eq!(input["hook_event_name"], "Stop");
    assert_eq!(asked[0].model, None);
}

#[tokio::test]
async fn an_answer_that_is_not_the_json_or_a_failed_model_lets_the_action_go_on() {
    let answers = [
        (
            FakeModel::answering("Pode, sim."),
            "o modelo não respondeu com o JSON {\"ok\": …, \"reason\": …}",
        ),
        (
            FakeModel::answering(r#"{"ok": "não", "reason": "x"}"#),
            "o modelo não respondeu com o JSON {\"ok\": …, \"reason\": …}",
        ),
        (
            FakeModel::answering(r#"{"ok": false, "reason": 3}"#),
            "o modelo não respondeu com o JSON {\"ok\": …, \"reason\": …}",
        ),
        (
            FakeModel::answering(r#"{"ok": false, "reason": "x", "impossible": "sim"}"#),
            "o modelo não respondeu com o JSON {\"ok\": …, \"reason\": …}",
        ),
        (
            FakeModel::failing("API Error: 529 sobrecarregado"),
            "API Error: 529 sobrecarregado",
        ),
    ];
    for (model, reason) in answers {
        let bench = Bench::new();
        let hooks = block(HookEvent::PreToolUse, None, &[prompt("Pode?", &json!({}))]);
        let firing = tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" }));

        let outcome = bench.fire_in(&model.session(&bench), &hooks, &firing).await;

        assert_eq!(decided(&outcome), (None, None, vec![]), "{reason}");
        assert_eq!(
            common::notices(&outcome),
            [(HookNoticeKind::Failed, reason.to_owned())]
        );
    }
}

#[tokio::test]
async fn a_failure_blocks_with_on_failure_block_and_a_session_without_model_fails() {
    let bench = Bench::new();
    let hooks = block(
        HookEvent::PreToolUse,
        None,
        &[prompt("Pode?", &json!({ "onFailure": "block" }))],
    );
    let firing = tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" }));

    let outcome = bench.fire(&hooks, &firing).await;

    assert_eq!(
        outcome.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "nenhum modelo está ao alcance deste hook".to_owned(),
        })
    );
}

#[tokio::test]
async fn an_event_that_does_not_take_the_type_skips_the_hook_without_asking() {
    let bench = Bench::new();
    let model = FakeModel::answering(r#"{"ok": false, "reason": "não"}"#);
    let hooks = block(HookEvent::PreCompact, None, &[prompt("Pode?", &json!({}))]);

    let outcome = bench
        .fire_in(
            &model.session(&bench),
            &hooks,
            &common::firing(HookEvent::PreCompact, Some("auto")),
        )
        .await;

    assert_eq!(outcome.refusal, None);
    assert_eq!(
        common::notices(&outcome),
        [(
            HookNoticeKind::Skipped,
            "o Claude Code não roda hooks `prompt` no PreCompact".to_owned()
        )]
    );
    assert!(model.asked().is_empty());
}

/// Um modelo que só responde quando o teste libera: cada resposta espera uma licença do portão,
/// ou um tempo do relógio do tokio, e nega com o número do pedido.
#[derive(Clone)]
struct HeldModel {
    asked: Arc<AtomicUsize>,
    gate: Arc<Semaphore>,
    after: Option<Duration>,
}

impl HeldModel {
    /// Um modelo cujas respostas esperam o teste liberar.
    fn gated() -> Self {
        Self {
            asked: Arc::default(),
            gate: Arc::new(Semaphore::new(0)),
            after: None,
        }
    }

    /// Um modelo que responde depois de `after` no relógio do tokio.
    fn slow(after: Duration) -> Self {
        Self {
            after: Some(after),
            ..Self::gated()
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn session(&self, bench: &Bench) -> Session {
        let model = self.clone();
        let source: PromptSource = Arc::new(move |_| {
            let number = model.asked.fetch_add(1, Ordering::SeqCst);
            let model = model.clone();
            Box::pin(async move {
                match model.after {
                    Some(after) => tokio::time::sleep(after).await,
                    None => model.gate.acquire().await.unwrap().forget(),
                }
                Ok(format!(r#"{{"ok": false, "reason": "pedido {number}"}}"#))
            })
        });
        Session {
            model: Some(source),
            ..bench.session()
        }
    }
}

/// Um bloco do `UserPromptSubmit` com `count` hooks `prompt` diferentes, com campos a mais.
fn many(count: usize, extra: &Value) -> Value {
    let handlers: Vec<Value> = (0..count)
        .map(|number| prompt(&format!("Pode {number}?"), extra))
        .collect();
    block(HookEvent::UserPromptSubmit, None, &handlers)
}

/// Cede a vez até a condição valer: o motor anda na mesma task do teste.
async fn until(condition: impl Fn() -> bool) {
    while !condition() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn at_most_twelve_prompt_hooks_of_an_event_run_at_once_and_the_others_start_as_they_finish() {
    let bench = Bench::new();
    let model = HeldModel::gated();
    let session = model.session(&bench);
    let hooks = many(PROMPT_LIMIT + 1, &json!({}));
    let firing = common::firing(HookEvent::UserPromptSubmit, None);

    let probe = async {
        until(|| model.asked() >= PROMPT_LIMIT).await;
        let running = model.asked();
        model.gate.add_permits(1);
        until(|| model.asked() > PROMPT_LIMIT).await;
        model.gate.add_permits(PROMPT_LIMIT);
        running
    };
    let (outcome, running) = tokio::join!(bench.fire_in(&session, &hooks, &firing), probe);

    assert_eq!(PROMPT_LIMIT, 12);
    assert_eq!(running, 12, "o 13º só começa quando um termina");
    assert_eq!(model.asked(), 13);
    let refusal = outcome.refusal.unwrap();
    assert_eq!(refusal.reason.lines().count(), 13, "{}", refusal.reason);
}

#[tokio::test(start_paused = true)]
async fn a_waiting_hook_has_its_whole_timeout_from_when_it_starts() {
    let bench = Bench::new();
    let model = HeldModel::slow(Duration::from_secs(20));
    let hooks = many(PROMPT_LIMIT + 1, &json!({}));
    let started = tokio::time::Instant::now();

    let outcome = bench
        .fire_in(
            &model.session(&bench),
            &hooks,
            &common::firing(HookEvent::UserPromptSubmit, None),
        )
        .await;

    assert_eq!(
        started.elapsed(),
        Duration::from_secs(40),
        "12 respondem aos 20 s, e o 13º começa nessa hora"
    );
    assert!(
        outcome
            .notices
            .iter()
            .all(|notice| notice.kind == HookNoticeKind::Blocked),
        "{:?}",
        outcome.notices
    );
    assert_eq!(outcome.refusal.unwrap().reason.lines().count(), 13);
}

#[tokio::test(start_paused = true)]
async fn a_model_that_does_not_answer_times_out_at_thirty_seconds_or_at_the_declared_timeout() {
    for (extra, seconds) in [(json!({}), 30), (json!({ "timeout": 2 }), 2)] {
        let bench = Bench::new();
        let model = HeldModel::gated();
        let hooks = block(HookEvent::Stop, None, &[prompt("Pode parar?", &extra)]);
        let started = tokio::time::Instant::now();

        let outcome = bench
            .fire_in(
                &model.session(&bench),
                &hooks,
                &common::firing(HookEvent::Stop, None),
            )
            .await;

        assert_eq!(started.elapsed(), Duration::from_secs(seconds));
        assert_eq!(outcome.refusal, None, "o fim do prazo deixa o turno parar");
        assert_eq!(
            common::notices(&outcome),
            [(
                HookNoticeKind::Failed,
                format!("passou de {seconds} s e foi cancelado")
            )]
        );
    }
}

#[tokio::test]
async fn the_cancellation_stops_the_hooks_that_ask_and_the_ones_that_wait() {
    let bench = Bench::new();
    let model = HeldModel::gated();
    let session = model.session(&bench);
    let hooks = hooks_of(&many(PROMPT_LIMIT + 1, &json!({})));
    let cancel = CancellationToken::new();
    let firing = common::firing(HookEvent::UserPromptSubmit, None);

    let probe = async {
        until(|| model.asked() >= PROMPT_LIMIT).await;
        cancel.cancel();
    };
    let (outcome, ()) = tokio::join!(bench.engine.fire(&hooks, &session, &firing, &cancel), probe);

    assert!(outcome.interrupted);
    assert_eq!(outcome.refusal, None);
    assert_eq!(model.asked(), 12);
}

#[tokio::test]
async fn the_notices_show_the_first_line_of_the_prompt_cut_and_the_answer_may_come_in_a_fence() {
    let bench = Bench::new();
    let model = FakeModel::answering(
        "```json\n{\"ok\": false, \"reason\": \"faltou o changelog\", \"impossible\": null}\n```",
    );
    let text = "Confira se o pull request tem changelog, testes, documentação e a issue ligada\n\
                $ARGUMENTS";
    let hooks = block(HookEvent::PostToolBatch, None, &[prompt(text, &json!({}))]);

    let outcome = bench
        .fire_in(
            &model.session(&bench),
            &hooks,
            &common::firing(HookEvent::PostToolBatch, None),
        )
        .await;

    assert_eq!(
        outcome
            .refusal
            .as_ref()
            .map(|refusal| refusal.reason.as_str()),
        Some("faltou o changelog")
    );
    let labels: Vec<&str> = outcome
        .notices
        .iter()
        .map(|notice| notice.hook.as_str())
        .collect();
    assert_eq!(
        labels,
        ["Confira se o pull request tem changelog, testes, documentaçã…"]
    );
}

#[test]
fn a_prompt_hook_without_text_is_left_out() {
    let parsed = trama_hooks::parse(&json!({
        "Stop": [{ "hooks": [
            { "type": "prompt", "prompt": "  " },
            { "type": "prompt" },
            { "type": "prompt", "prompt": "Pode?", "model": " " },
        ] }],
    }));

    let problems: Vec<(&str, &str)> = parsed
        .problems
        .iter()
        .map(|problem| (problem.at.as_str(), problem.message.as_str()))
        .collect();
    assert_eq!(
        problems,
        [
            (
                "hooks.Stop[0].hooks[0]",
                "o hook `prompt` precisa de `prompt`"
            ),
            (
                "hooks.Stop[0].hooks[1]",
                "o hook `prompt` precisa de `prompt`"
            ),
        ]
    );
    assert!(matches!(
        &parsed.hooks[0].handler,
        trama_hooks::Handler::Prompt(prompt) if prompt.model.is_none() && !prompt.continue_on_block
    ));
}
