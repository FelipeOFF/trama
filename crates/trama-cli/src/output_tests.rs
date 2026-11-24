// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::time::Duration;

use serde_json::{Value, json};
use std::path::PathBuf;
use trama_core::{
    ChangedSetting, CompactionMethod, FailureCategory, HookEvent, HookNotice, HookNoticeKind,
    ModelRef, RunnerId, SettingsChange, SettingsChangeScope, StopReason, ThreadId, Timestamp,
    TokenUsage, Turn, TurnId, TurnState,
};

use trama_core::CheckoutId;
use trama_core::external::{ExternalContent, ExternalEvent, MessageKind, Patch, ToolCallPatch};
use trama_runtime::{CheckoutThread, ConfirmationPrompt, SyncWarning, TurnEvent};

use super::{CANCELLED, COMPLETED, FAILED, Output, QueuedFlags, status};

fn output(json: bool) -> Output<Vec<u8>, Vec<u8>> {
    Output::new(Vec::new(), Vec::new(), json)
}

fn shown(output: &Output<Vec<u8>, Vec<u8>>) -> (String, String) {
    (
        String::from_utf8(output.out.clone()).unwrap(),
        String::from_utf8(output.err.clone()).unwrap(),
    )
}

fn turn(state: TurnState, usage: Option<TokenUsage>) -> Turn {
    Turn {
        id: TurnId::new(),
        thread_id: ThreadId::new(),
        index: 0,
        runner_id: RunnerId::new(),
        model: ModelRef {
            provider_id: "anthropic".to_owned(),
            model_id: "claude-opus-5-5".to_owned(),
            effort: None,
        },
        state,
        usage,
        started_at: Timestamp::from_millis(0),
        finished_at: Some(Timestamp::from_millis(1)),
    }
}

fn text(text: &str) -> TurnEvent {
    TurnEvent::Text {
        index: 0,
        text: text.to_owned(),
    }
}

fn retrying(wait: Duration) -> TurnEvent {
    TurnEvent::Retrying {
        attempt: 1,
        wait,
        category: FailureCategory::Overloaded,
        message: "Overloaded".to_owned(),
    }
}

#[test]
fn the_exit_status_follows_the_final_state_of_the_turn() {
    let failed = TurnState::Failed {
        category: FailureCategory::Network,
        message: "caiu".to_owned(),
        resume_at: None,
    };
    let completed = TurnState::Completed {
        stop: StopReason::MaxTokens,
    };

    assert_eq!(status(&completed), COMPLETED);
    assert_eq!(status(&failed), FAILED);
    assert_eq!(status(&TurnState::Cancelled), CANCELLED);
    assert_eq!((COMPLETED, FAILED, CANCELLED), (0, 1, 130));
}

#[test]
fn a_new_attempt_is_shown_when_it_repeats_shown_text_or_waits_three_seconds() {
    let mut output = output(false);

    output.event(&retrying(Duration::from_millis(200)));
    let silent = shown(&output).1;
    output.event(&retrying(Duration::from_secs(3)));
    output.event(&text("Olá"));
    output.event(&retrying(Duration::from_millis(200)));

    assert_eq!(
        silent, "",
        "uma espera curta sem texto mostrado é silenciosa"
    );
    assert_eq!(
        shown(&output),
        (
            "Olá\n".to_owned(),
            "· nova tentativa (1) em 3,0 s: Overloaded\n· nova tentativa (1) em 0,2 s: Overloaded\n"
                .to_owned()
        )
    );
}

#[test]
fn each_thinking_block_is_announced_once_on_stderr() {
    let mut output = output(false);
    let thinking = |index| TurnEvent::Thinking {
        index,
        text: "hmm".to_owned(),
    };

    for event in [thinking(0), thinking(0), text("Oi"), thinking(1)] {
        output.event(&event);
    }

    assert_eq!(
        shown(&output),
        ("Oi".to_owned(), "· pensando…\n· pensando…\n".to_owned())
    );
}

#[test]
fn each_tool_gets_a_short_line_on_stderr_and_the_reply_resumes_on_a_new_line() {
    let mut output = output(false);
    let tool = |name: &str, summary: &str| TurnEvent::ToolStarted {
        id: format!("toolu_{name}"),
        name: name.to_owned(),
        summary: summary.to_owned(),
    };

    for event in [
        text("Vou ler."),
        tool("read_file", "src/main.rs"),
        tool("apaga_tudo", ""),
        text("Li."),
    ] {
        output.event(&event);
    }

    assert_eq!(
        shown(&output),
        (
            "Vou ler.\nLi.".to_owned(),
            "· read_file src/main.rs\n· apaga_tudo\n".to_owned()
        )
    );
}

#[test]
fn each_hook_notice_gets_a_line_on_stderr_with_the_event_the_tool_and_what_the_hook_did() {
    let mut output = output(false);
    let notice = |event, subject: Option<&str>, kind, text: &str| {
        TurnEvent::Hook(HookNotice {
            event,
            subject: subject.map(str::to_owned),
            hook: "./hook.sh".to_owned(),
            kind,
            text: text.to_owned(),
        })
    };

    for event in [
        text("Vou rodar."),
        notice(
            HookEvent::PreToolUse,
            Some("Bash"),
            HookNoticeKind::Context,
            "rode os testes",
        ),
        notice(
            HookEvent::PreToolUse,
            Some("Bash"),
            HookNoticeKind::Message,
            "cuidado",
        ),
        notice(
            HookEvent::PreToolUse,
            Some("Read"),
            HookNoticeKind::Rewrote,
            "{}",
        ),
        notice(
            HookEvent::PostToolUse,
            Some("Read"),
            HookNoticeKind::Rewrote,
            "curto",
        ),
        notice(
            HookEvent::PostToolUseFailure,
            None,
            HookNoticeKind::Failed,
            " \n",
        ),
        notice(
            HookEvent::Stop,
            None,
            HookNoticeKind::Ignored,
            "o turno já continuou 8 vezes seguidas",
        ),
    ] {
        output.event(&event);
    }

    assert_eq!(
        shown(&output),
        (
            "Vou rodar.\n".to_owned(),
            "· hook PreToolUse em Bash `./hook.sh` acrescentou contexto: rode os testes\n\
             · hook PreToolUse em Bash `./hook.sh` avisou: cuidado\n\
             · hook PreToolUse em Read `./hook.sh` reescreveu o input: {}\n\
             · hook PostToolUse em Read `./hook.sh` trocou o resultado: curto\n\
             · hook PostToolUseFailure `./hook.sh` falhou, e o turno seguiu\n\
             · hook Stop `./hook.sh` foi ignorado: o turno já continuou 8 vezes seguidas\n"
                .to_owned()
        )
    );
}

#[test]
fn a_reply_that_stopped_short_or_was_cancelled_says_why_on_stderr() {
    let cases = [
        (
            StopReason::MaxTokens,
            "· a resposta parou no limite de saída do modelo\n",
        ),
        (StopReason::Refusal, "· o modelo recusou responder\n"),
        (StopReason::EndTurn, ""),
    ];
    for (stop, note) in cases {
        let mut output = output(false);
        output.event(&text("linha\n"));
        output.outcome(&turn(TurnState::Completed { stop }, None));
        assert_eq!(shown(&output), ("linha\n".to_owned(), note.to_owned()));
    }

    let mut output = output(false);
    output.event(&text("Ol"));
    output.outcome(&turn(TurnState::Cancelled, None));
    assert_eq!(
        shown(&output),
        ("Ol\n".to_owned(), "· turno cancelado\n".to_owned())
    );
}

#[test]
fn json_holds_only_the_result_with_the_failure_and_its_resume_time() {
    let mut output = in_utc(true);
    let failed = turn(
        TurnState::Failed {
            category: FailureCategory::RateLimited,
            message: "API Error: 429 devagar".to_owned(),
            resume_at: Some(Timestamp::from_millis(1_763_316_000_000)),
        },
        Some(TokenUsage {
            input: 3,
            output: 0,
            cache_read: 1,
            cache_write: 2,
            cache_write_split: None,
        }),
    );

    output.event(&text("parcial"));
    output.outcome(&failed);

    let (out, err) = shown(&output);
    let result: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        result,
        json!({
            "thread": failed.thread_id.to_string(),
            "turn": failed.id.to_string(),
            "state": "failed",
            "stop_reason": null,
            "failure": {
                "category": "rate_limited",
                "message": "API Error: 429 devagar",
                "resume_at": 1_763_316_000_000_i64,
            },
            "usage": {
                "input": 3, "output": 0, "cache_read": 1, "cache_write": 2,
                "cache_write_5m": null, "cache_write_1h": null,
            },
        })
    );
    assert_eq!(out.lines().count(), 1);
    assert_eq!(
        err,
        "erro: rate_limited: API Error: 429 devagar\n\
         · o limite de uso volta em 2025-11-16 18:00:00 +00:00\n"
    );
}

#[test]
fn leaving_on_the_second_ctrl_c_closes_the_reply_line_and_says_so() {
    let mut output = output(false);
    output.event(&text("Olá"));

    output.abandoned();

    assert_eq!(
        shown(&output),
        (
            "Olá\n".to_owned(),
            "· saindo sem esperar o turno terminar\n".to_owned()
        )
    );
}

/// 2026-11-18 15:04:05 UTC.
const RESUME_AT: Timestamp = Timestamp::from_millis(1_795_014_245_000);

fn in_utc(json: bool) -> Output<Vec<u8>, Vec<u8>> {
    let mut output = output(json);
    output.zone = jiff::tz::TimeZone::UTC;
    output
}

#[test]
fn a_waiting_turn_shows_when_it_continues_and_says_when_it_resumed() {
    let mut output = in_utc(false);
    output.event(&text("Olá"));

    output.event(&TurnEvent::Waiting {
        resume_at: RESUME_AT,
    });
    output.event(&TurnEvent::Resumed);

    assert_eq!(
        shown(&output),
        (
            "Olá\n".to_owned(),
            "· limite de uso: o turno continua em 2026-11-18 15:04:05 +00:00 (Ctrl-C cancela)\n\
             · o limite de uso voltou: o turno continua\n"
                .to_owned()
        )
    );
}

#[test]
fn a_usage_limit_without_auto_resume_shows_when_the_limit_returns() {
    let mut output = in_utc(false);

    output.outcome(&turn(
        TurnState::Failed {
            category: FailureCategory::RateLimited,
            message: "API Error: 429 limite".to_owned(),
            resume_at: Some(RESUME_AT),
        },
        None,
    ));

    assert_eq!(
        shown(&output).1,
        "erro: rate_limited: API Error: 429 limite\n\
         · o limite de uso volta em 2026-11-18 15:04:05 +00:00\n"
    );
}

fn agent(message: &str, piece: &str) -> TurnEvent {
    TurnEvent::External(ExternalEvent::MessageChunk {
        kind: MessageKind::Agent,
        message_id: message.to_owned(),
        content: ExternalContent::Text {
            text: piece.to_owned(),
        },
    })
}

#[test]
fn the_messages_of_the_agent_go_to_stdout_in_paragraphs_and_tool_calls_to_stderr() {
    let mut output = output(false);
    let tool = TurnEvent::External(ExternalEvent::ToolCall(ToolCallPatch {
        title: Patch::Set("Ler main.rs".to_owned()),
        ..ToolCallPatch::new("call-1")
    }));

    for event in [
        agent("msg-1", "Vou ler."),
        tool,
        agent("msg-2", "Pronto."),
        agent("msg-3", "Mais\n"),
    ] {
        output.event(&event);
    }

    assert_eq!(
        shown(&output),
        (
            "Vou ler.\n\nPronto.\n\nMais\n".to_owned(),
            "· Ler main.rs\n".to_owned()
        )
    );
}

#[test]
fn with_json_the_messages_of_the_agent_stay_out_of_stdout() {
    let mut output = output(true);

    output.event(&agent("msg-1", "Vou ler."));
    output.event(&agent("msg-2", "Pronto."));

    assert_eq!(shown(&output), (String::new(), String::new()));
}

#[test]
fn the_jev_compaction_and_its_fallback_get_a_line_on_stderr() {
    let mut output = output(false);

    output.event(&text("Lendo"));
    output.event(&TurnEvent::JevFallback {
        message: "o Jev recusou o request (500): indisponível".to_owned(),
    });
    output.event(&TurnEvent::Compacted {
        method: CompactionMethod::Jev,
    });

    assert_eq!(
        shown(&output),
        (
            "Lendo\n".to_owned(),
            "· o Jev não compactou a thread (o Jev recusou o request (500): indisponível); vale \
             o método da referência\n\
             · a thread foi compactada (Jev)\n"
                .to_owned()
        )
    );
}

#[test]
fn the_sync_after_the_turn_shows_its_warnings_and_its_failure() {
    let mut output = output(false);
    let checkout = CheckoutId::new();

    output.event(&TurnEvent::Synced {
        warnings: vec![
            SyncWarning::NotWritable {
                reason: "somente leitura".to_owned(),
            },
            SyncWarning::RepositoryNotWritable {
                checkout,
                reason: "sem permissão".to_owned(),
            },
            SyncWarning::Postponed {
                checkout,
                path: PathBuf::from("src/main.rs"),
                reason: trama_db::PostponeReason::Changed,
            },
            SyncWarning::RepositorySkipped {
                checkout,
                reason: "a pasta sumiu".to_owned(),
            },
        ],
    });
    output.event(&TurnEvent::SyncFailed {
        message: "o banco está ocupado".to_owned(),
    });

    assert_eq!(
        shown(&output).1,
        "· o checkout não aceita escrita: somente leitura\n\
         · um repositório do checkout não aceita escrita: sem permissão\n\
         · src/main.rs ficou para o próximo sync: o arquivo mudou no disco depois do último sync\n\
         · um repositório do checkout ficou fora do sync: a pasta sumiu\n\
         · o checkout não foi sincronizado com a árvore: o banco está ocupado\n"
    );
}

#[test]
fn the_repeat_guard_notices_go_to_stderr_after_the_open_line() {
    let mut output = output(false);

    output.event(&text("Lendo"));
    output.event(&TurnEvent::RepeatedToolCall {
        name: "read_file".to_owned(),
    });
    output.event(&TurnEvent::ToolLoopStopped {
        name: "read_file".to_owned(),
    });

    let (out, err) = shown(&output);
    assert_eq!(out, "Lendo\n");
    assert_eq!(
        err,
        "· aviso: `read_file` rodou com a mesma entrada em 3 rodadas seguidas, sem mudança no \
         disco\n\
         · o turno parou: depois do aviso sobre `read_file`, 2 rodadas passaram sem edição\n"
    );
}

#[test]
fn a_hook_left_out_says_that_only_it_is_out_and_the_settings_warning_keeps_its_text() {
    let mut output = output(false);

    output.event(&text("Lendo"));
    output.event(&TurnEvent::HooksLeftOut {
        problems: vec![
            "o hook `hooks.PreToolUse[0]` em /casa/.claude/settings.json não vale e fica de fora: \
             o matcher \"Bash(\" não é uma regex válida"
                .to_owned(),
        ],
    });
    output.event(&TurnEvent::SettingsRejected {
        problems: vec!["a setting `sandbox` não vale".to_owned()],
    });

    assert_eq!(
        shown(&output).1,
        "· aviso: o hook `hooks.PreToolUse[0]` em /casa/.claude/settings.json não vale e fica de \
         fora: o matcher \"Bash(\" não é uma regex válida; os outros hooks valem\n\
         · aviso: a setting `sandbox` não vale; o Trama segue com as settings que valiam antes\n"
    );
}

#[test]
fn a_mcp_server_left_out_is_a_warning_on_its_own_line() {
    let mut output = output(false);

    output.event(&text("Lendo"));
    output.event(&TurnEvent::McpServersLeftOut {
        problems: vec![
            "o servidor MCP `antigo` em /casa/.mcp.json fica de fora: o transporte WebSocket não \
             é falado pelo Trama"
                .to_owned(),
        ],
    });

    assert_eq!(
        shown(&output).1,
        "· aviso: o servidor MCP `antigo` em /casa/.mcp.json fica de fora: o transporte \
         WebSocket não é falado pelo Trama\n"
    );
}

#[test]
fn a_queued_message_shows_what_the_prompt_hooks_did_before_the_queue_note() {
    let mut output = output(false);
    let thread = ThreadId::new();
    let queued = trama_core::QueuedMessage {
        id: trama_core::QueuedId::new(),
        thread_id: thread,
        seq: 0,
        content: vec![
            trama_core::ContentBlock::Text {
                text: "Na fila".to_owned(),
            },
            trama_core::ContentBlock::Hook(HookNotice {
                event: HookEvent::UserPromptSubmit,
                subject: None,
                hook: "./hook.sh".to_owned(),
                kind: HookNoticeKind::Context,
                text: "hoje é sexta".to_owned(),
            }),
        ],
        created_at: Timestamp::from_millis(0),
    };

    output.queued(
        &queued,
        QueuedFlags {
            model: false,
            sandbox: false,
        },
    );

    assert_eq!(
        shown(&output).1,
        format!(
            "· hook UserPromptSubmit `./hook.sh` acrescentou contexto: hoje é sexta\n\
             · a thread {thread} tem um turno aberto: a mensagem ficou na fila, e quem executa o \
             turno a lê na próxima pausa\n"
        )
    );
}

/// Uma mudança nos hooks e nos servidores MCP do arquivo do workspace.
fn settings_change(barred: bool) -> SettingsChange {
    SettingsChange {
        file: PathBuf::from("/ws/.trama/settings.json"),
        scope: SettingsChangeScope::Workspace,
        keys: vec![
            ChangedSetting {
                key: "hooks.PreToolUse".to_owned(),
                value: Some(json!([{ "hooks": [{ "type": "command", "command": "./x.sh" }] }])),
            },
            ChangedSetting {
                key: "mcp.servers.docs".to_owned(),
                value: None,
            },
        ],
        barred,
    }
}

#[test]
fn a_settings_change_shows_each_key_with_the_new_command_on_its_own_line() {
    let mut output = output(false);

    output.event(&text("Lendo"));
    output.event(&TurnEvent::SettingsChanged(settings_change(false)));
    output.event(&TurnEvent::SettingsChanged(SettingsChange {
        file: PathBuf::from("/inst/settings.json"),
        scope: SettingsChangeScope::Instance,
        keys: vec![ChangedSetting {
            key: "disableAllHooks".to_owned(),
            value: Some(json!(true)),
        }],
        barred: true,
    }));

    assert_eq!(
        shown(&output).1,
        "· settings: hooks.PreToolUse mudou no arquivo do workspace /ws/.trama/settings.json: \
         [{\"hooks\":[{\"type\":\"command\",\"command\":\"./x.sh\"}]}]\n\
         · settings: mcp.servers.docs saiu do arquivo do workspace /ws/.trama/settings.json\n\
         · settings: disableAllHooks mudou no arquivo da instância /inst/settings.json, e um hook \
         ConfigChange barrou a mudança: true\n"
    );
}

#[test]
fn a_settings_change_in_a_claude_code_file_names_the_scope_of_the_file() {
    let mut output = output(false);
    let change = |file: &str, scope| SettingsChange {
        file: PathBuf::from(file),
        scope,
        keys: vec![ChangedSetting {
            key: "mcpServers.docs".to_owned(),
            value: Some(json!({ "command": "docs" })),
        }],
        barred: false,
    };

    for (file, scope) in [
        ("/casa/.claude.json", SettingsChangeScope::ClaudeUser),
        ("/ws/.mcp.json", SettingsChangeScope::ClaudeProject),
        (
            "/ws/.claude/settings.local.json",
            SettingsChangeScope::ClaudeLocal,
        ),
    ] {
        output.event(&TurnEvent::SettingsChanged(change(file, scope)));
    }

    assert_eq!(
        shown(&output).1,
        "· settings: mcpServers.docs mudou no arquivo do usuário no Claude Code \
         /casa/.claude.json: {\"command\":\"docs\"}\n\
         · settings: mcpServers.docs mudou no arquivo do projeto no Claude Code /ws/.mcp.json: \
         {\"command\":\"docs\"}\n\
         · settings: mcpServers.docs mudou no arquivo local do Claude Code \
         /ws/.claude/settings.local.json: {\"command\":\"docs\"}\n"
    );
}

fn working(id: &str, title: Option<&str>, remotes: &[&str]) -> CheckoutThread {
    CheckoutThread {
        thread: id.parse().unwrap(),
        title: title.map(str::to_owned),
        same_folder: remotes.is_empty(),
        remotes: remotes.iter().map(|name| (*name).to_owned()).collect(),
    }
}

#[test]
fn the_threads_of_the_checkout_show_up_to_four_with_title_and_short_id_and_then_how_many_more() {
    let mut output = output(false);
    let ids = [
        "0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0f9",
        "1a2b3c4d-5e6f-4a8b-9c0d-1e2f3a4b5c6d",
        "2b3c4d5e-6f7a-4b9c-8d1e-2f3a4b5c6d7e",
        "3c4d5e6f-7a8b-4c0d-9e2f-3a4b5c6d7e8f",
        "4d5e6f7a-8b9c-4d1e-8f3a-4b5c6d7e8f9a",
        "5e6f7a8b-9c0d-4e2f-9a4b-5c6d7e8f9a0b",
    ];

    output.event(&text("Lendo"));
    output.event(&TurnEvent::CheckoutThreads {
        threads: vec![
            working(ids[0], Some("Refatora o parser"), &[]),
            working(ids[1], None, &["vps", "outra"]),
            working(ids[2], Some("c"), &[]),
            working(ids[3], Some("d"), &[]),
        ],
    });
    output.event(&TurnEvent::CheckoutThreads {
        threads: ids.iter().map(|id| working(id, Some("t"), &[])).collect(),
    });
    output.event(&TurnEvent::CheckoutThreads {
        threads: Vec::new(),
    });

    assert_eq!(
        shown(&output).1,
        "· aviso: outras threads têm turno aberto neste checkout e as mudanças podem se cruzar: \
         \"Refatora o parser\" (0f1e2d3c), sem título (1a2b3c4d) em @vps e @outra, \"c\" \
         (2b3c4d5e), \"d\" (3c4d5e6f)\n\
         · aviso: outras threads têm turno aberto neste checkout e as mudanças podem se cruzar: \
         \"t\" (0f1e2d3c), \"t\" (1a2b3c4d), \"t\" (2b3c4d5e), \"t\" (3c4d5e6f) e mais 2\n\
         · aviso: nenhuma outra thread tem turno aberto neste checkout agora\n"
    );
}

#[test]
fn the_isolation_notice_and_an_unanswered_confirmation_go_to_stderr() {
    let mut output = output(false);
    output.event(&TurnEvent::IsolationNotice {
        notice: "a thread trabalha no checkout isolado em /tmp/x".to_owned(),
    });
    let (prompt, _answer) =
        ConfirmationPrompt::new("merge_checkout", "o agente quer mesclar".to_owned());
    output.event(&TurnEvent::Confirmation(prompt));

    let (out, err) = shown(&output);
    assert_eq!(out, "");
    assert_eq!(
        err,
        "· aviso: a thread trabalha no checkout isolado em /tmp/x\n\
         · o Trama pediu confirmação: o agente quer mesclar; sem terminal para responder, a tool \
         não rodou\n"
    );
}
