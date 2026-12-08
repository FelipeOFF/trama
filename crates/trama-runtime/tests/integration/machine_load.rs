//! O monitor da máquina pela API do runtime (K03, K26 a K30 do grill do M5b): o amostrador falso
//! escolhe o uso, a pessoa recebe um evento só quando o nível muda, e o agente recebe a linha
//! `<machine-load>` no próximo resultado de tool, de novo só quando o uso piora, e a volta ao
//! normal.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::machine::FakeMachine;
use common::{Env, Piece, Reply, TestServer, finish, next, tool_use_block};
use serde_json::json;
use tokio::sync::Notify;
use trama_core::{
    ContentBlock, LoadLevel, MachineLoad, MachineResource, ResourceLoad, Role, ThreadId,
};
use trama_runtime::{MachineSample, ModelSpec, Prompt, TurnEvent, TurnHandle};

const UNDER_LOAD: &str = "<machine-load>This machine is under load: memory 91% (limit 90%), 1 \
                          turn open, 8 cores. Use fewer parallel jobs (for example -j \
                          8).</machine-load>";
const NEAR: &str = "<machine-load>This machine is under load: memory 87% (limit 90%), 1 turn \
                    open, 8 cores. Use fewer parallel jobs (for example -j 8).</machine-load>";
const NORMAL: &str = "<machine-load>Machine load is back to normal.</machine-load>";

struct Machine {
    server: TestServer,
    env: Env,
    machine: FakeMachine,
}

impl Machine {
    async fn new(machine: FakeMachine) -> Self {
        Self::with(machine, &[]).await
    }

    async fn with(machine: FakeMachine, settings: &[(&str, serde_json::Value)]) -> Self {
        let server = TestServer::start().await;
        let fake = machine.clone();
        let settings: Vec<_> = settings
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect();
        let env = Env::with(&server, move |options| {
            let options = options
                .with_machine_sampler(fake)
                .with_setting("machine.interval_ms", 5);
            settings.into_iter().fold(options, |options, (key, value)| {
                options.with_setting(&key, value)
            })
        })
        .await;
        for round in 0..5 {
            std::fs::write(env.project().join(format!("f{round}.txt")), "a\n").unwrap();
        }
        Self {
            server,
            env,
            machine,
        }
    }

    /// Roteiriza `rounds` rodadas que leem um arquivo cada, `f<rodada>.txt`, cada uma presa até o teste soltar, e uma
    /// final com texto, também presa. Devolve as travas, na ordem.
    fn script(&self, rounds: usize) -> Vec<Arc<Notify>> {
        let mut releases = Vec::new();
        for round in 0..=rounds {
            let release = Arc::new(Notify::new());
            let body = if round < rounds {
                message_start(&format!("msg_{round}"), 10)
                    + &tool_use_block(
                        0,
                        &format!("toolu_{round}"),
                        "read_file",
                        &json!({ "path": format!("f{round}.txt") }),
                    )
                    + &message_end("tool_use", 5)
            } else {
                message_start("msg_fim", 10)
                    + &text_block(0, &["Pronto."])
                    + &message_end("end_turn", 1)
            };
            let mut reply = Reply::sse(body);
            reply.body.insert(0, Piece::Wait(Arc::clone(&release)));
            self.server.reply(reply);
            releases.push(release);
        }
        releases
    }

    /// Espera o request `index` chegar ao servidor: a rodada dele já passou do começo.
    fn requested(&self, index: usize) {
        let started = std::time::Instant::now();
        while self
            .server
            .requests()
            .iter()
            .filter(|request| request.path == "/v1/messages")
            .count()
            <= index
        {
            assert!(started.elapsed() < common::PATIENCE, "o request não chegou");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// As mudanças de nível que o transcript guardou para a pessoa.
    fn records(&self, thread: ThreadId) -> Vec<MachineLoad> {
        let transcript = self.env.other_connection().load_transcript(thread).unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| common::conversation(&record.messages))
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Machine(load) => Some(load.clone()),
                _ => None,
            })
            .collect()
    }

    fn transcript_texts(&self, thread: ThreadId) -> Vec<(Role, String)> {
        let transcript = self.env.other_connection().load_transcript(thread).unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| common::conversation(&record.messages))
            .flat_map(|message| {
                message.content.iter().filter_map(move |block| match block {
                    ContentBlock::Text { text } => Some((message.role, text.clone())),
                    ContentBlock::ToolResult { content, .. } => {
                        Some((message.role, content.clone()))
                    }
                    _ => None,
                })
            })
            .collect()
    }
}

fn memory(level: LoadLevel, value: u64) -> MachineLoad {
    MachineLoad {
        resources: vec![ResourceLoad {
            resource: MachineResource::Memory,
            level,
            value,
            limit: 90,
        }],
        turns_open: 1,
        cores: 8,
    }
}

/// Lê os eventos do turno até o próximo do monitor da máquina.
async fn machine_event(handle: &mut TurnHandle) -> MachineLoad {
    loop {
        match next(handle).await {
            Some(TurnEvent::MachineLoad(load)) => return load,
            Some(_) => {}
            None => panic!("o turno terminou sem o evento do monitor"),
        }
    }
}

/// Os resultados de tool da thread, na ordem.
fn results(texts: &[(Role, String)]) -> Vec<&str> {
    texts
        .iter()
        .filter(|(role, text)| *role == Role::User && !text.starts_with("Trabalhe"))
        .map(|(_, text)| text.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_line_rides_the_next_tool_result_once_comes_back_when_worse_and_then_normal() {
    let machine = Machine::new(FakeMachine::memory(50.0)).await;
    let releases = machine.script(4);
    let mut handle = machine.env.start("Trabalhe").await;

    // Rodada 0: a memória chega perto do teto enquanto o modelo responde.
    machine.requested(0);
    machine.machine.set_memory(87.0);
    assert_eq!(
        machine_event(&mut handle).await,
        memory(LoadLevel::Near, 87)
    );
    // O nível não muda nas amostras seguintes: nenhum evento novo.
    machine.machine.wait_samples(5);
    releases[0].notify_one();

    // Rodada 1: nada mudou; a linha não volta.
    machine.requested(1);
    releases[1].notify_one();

    // Rodada 2: a memória passa do teto, e o uso piorou.
    machine.requested(2);
    machine.machine.set_memory(91.0);
    assert_eq!(
        machine_event(&mut handle).await,
        memory(LoadLevel::Above, 91)
    );
    releases[2].notify_one();

    // Rodada 3: a memória volta ao normal depois de 3 amostras abaixo.
    machine.requested(3);
    machine.machine.set_memory(40.0);
    let normal = machine_event(&mut handle).await;
    assert!(normal.is_normal(), "{normal:?}");
    machine.machine.wait_samples(5);
    releases[3].notify_one();
    releases[4].notify_one();

    let (events, outcome) = finish(handle).await;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::MachineLoad(_))),
        "{events:?}"
    );
    let texts = machine.transcript_texts(outcome.turn.thread_id);
    assert_eq!(
        results(&texts),
        vec![
            format!("     1\ta\n\n\n{NEAR}").as_str(),
            "     1\ta\n",
            format!("     1\ta\n\n\n{UNDER_LOAD}").as_str(),
            format!("     1\ta\n\n\n{NORMAL}").as_str(),
        ]
    );
    // A pessoa tem cada mudança de nível no transcript, uma vez.
    let normal = MachineLoad {
        resources: Vec::new(),
        ..memory(LoadLevel::Ok, 0)
    };
    assert_eq!(
        machine.records(outcome.turn.thread_id),
        vec![
            memory(LoadLevel::Near, 87),
            memory(LoadLevel::Above, 91),
            normal
        ]
    );
    // A linha entra no fim do contexto: o prefixo de cada request segue o do anterior.
    let messages: Vec<Vec<serde_json::Value>> = machine
        .server
        .requests()
        .iter()
        .filter(|request| request.path == "/v1/messages")
        .map(|request| {
            common::without_checkout_path(&request.json())["messages"]
                .as_array()
                .unwrap()
                .clone()
        })
        .collect();
    assert_eq!(messages.len(), 5);
    for pair in messages.windows(2) {
        assert_eq!(pair[1][..pair[0].len()], pair[0][..]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn below_the_limit_nothing_reaches_the_model_and_no_event_leaves() {
    let machine = Machine::new(FakeMachine::memory(80.0)).await;
    let releases = machine.script(1);
    let handle = machine.env.start("Trabalhe").await;
    machine.requested(0);
    machine.machine.wait_samples(5);
    for release in &releases {
        release.notify_one();
    }

    let (events, outcome) = finish(handle).await;

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::MachineLoad(_)))
    );
    let texts = machine.transcript_texts(outcome.turn.thread_id);
    assert_eq!(results(&texts), vec!["     1\ta\n"]);
    let bodies: Vec<String> = machine
        .server
        .requests()
        .iter()
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect();
    assert!(bodies.iter().all(|body| !body.contains("machine-load")));
    assert!(machine.records(outcome.turn.thread_id).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_opens_under_load_gets_the_line_in_a_message_before_its_first_request() {
    let machine = Machine::new(FakeMachine::memory(95.0)).await;
    // A primeira thread segura a máquina medida enquanto a segunda abre.
    let first = machine.script(0);
    let mut held = machine.env.start("Trabalhe").await;
    machine.requested(0);
    assert_eq!(
        machine_event(&mut held).await.resources[0].level,
        LoadLevel::Above
    );
    machine.server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Ok."]) + &message_end("end_turn", 1),
    ));

    let (events, outcome) = finish(machine.env.start("Outra").await).await;
    first[0].notify_one();
    finish(held).await;

    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TurnEvent::MachineLoad(_)))
            .count(),
        1
    );
    // A primeira thread segue em streaming com a reserva viva, então o aviso conta os dois
    // turnos e sugere metade dos núcleos.
    let line = "<machine-load>This machine is under load: memory 95% (limit 90%), 2 turns \
                open, 8 cores. Use fewer parallel jobs (for example -j 4).</machine-load>";
    // As duas threads dividem o checkout, e o aviso dele (#127) entra antes; ele não é deste
    // teste.
    let mut texts = machine.transcript_texts(outcome.turn.thread_id);
    texts.retain(|(_, text)| !text.starts_with("<checkout-threads>"));
    assert_eq!(
        texts,
        vec![
            (Role::User, "Outra".to_owned()),
            (Role::User, line.to_owned()),
            (Role::Assistant, "Ok.".to_owned()),
        ]
    );
    let last = machine.server.requests().last().unwrap().json();
    assert!(last.to_string().contains("memory 95% (limit 90%)"));
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_monitor_off_nothing_is_measured_and_no_notice_leaves() {
    // Uma outra chave `machine.*` que não vale fica no padrão dela e não religa o monitor.
    for invalid in [None, Some(("machine.limit_percent", json!("alto")))] {
        let settings: Vec<_> = std::iter::once(("machine.monitor", json!(false)))
            .chain(invalid)
            .collect();
        let machine = Machine::with(FakeMachine::memory(99.0), &settings).await;
        let releases = machine.script(1);
        let handle = machine.env.start("Trabalhe").await;
        machine.requested(0);
        releases[0].notify_one();
        machine.requested(1);
        releases[1].notify_one();

        let (events, outcome) = finish(handle).await;

        assert_eq!(machine.machine.samples(), 0);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TurnEvent::MachineLoad(_)))
        );
        let texts = machine.transcript_texts(outcome.turn.thread_id);
        assert_eq!(results(&texts), vec!["     1\ta\n"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_sampler_delays_no_turn() {
    let fake = FakeMachine::memory(99.0);
    fake.block();
    let machine = Machine::new(fake).await;
    let releases = machine.script(2);
    for release in &releases {
        release.notify_one();
    }

    let (events, outcome) = finish(machine.env.start("Trabalhe").await).await;

    assert!(matches!(
        outcome.turn.state,
        trama_core::TurnState::Completed { .. }
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::MachineLoad(_)))
    );
    machine.machine.release();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_disk_is_measured_in_the_checkout_and_the_instance_folders() {
    let fake = FakeMachine::default();
    fake.set(MachineSample {
        disk_free_gib: Some(12.4),
        cores: 4,
        ..MachineSample::default()
    });
    let machine = Machine::new(fake).await;
    let releases = machine.script(1);
    let mut handle = machine.env.start("Trabalhe").await;
    machine.requested(0);
    let load = machine_event(&mut handle).await;
    for release in &releases {
        release.notify_one();
    }
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        load.resources,
        vec![ResourceLoad {
            resource: MachineResource::Disk,
            level: LoadLevel::Above,
            value: 12,
            limit: 20,
        }]
    );
    let folders = machine.machine.folders();
    assert!(folders.contains(&machine.env.instance()), "{folders:?}");
    let project = machine.env.project().canonicalize().unwrap();
    assert!(
        folders
            .iter()
            .any(|folder| folder.canonicalize().ok().as_ref() == Some(&project)),
        "{folders:?}"
    );
    let texts = machine.transcript_texts(outcome.turn.thread_id);
    assert!(results(&texts)[0].ends_with(
        "<machine-load>This machine is under load: disk 12 GiB free (minimum 20 GiB), 1 turn \
         open, 4 cores. Use fewer parallel jobs (for example -j 4).</machine-load>"
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_sets_the_limit_and_the_margin_and_an_invalid_value_keeps_the_defaults() {
    let tuned = Machine::with(
        FakeMachine::memory(76.0),
        &[
            ("machine.limit_percent", json!(80)),
            ("machine.warn_margin_percent", json!(4)),
        ],
    )
    .await;
    let releases = tuned.script(0);
    let mut handle = tuned.env.start("Trabalhe").await;
    tuned.requested(0);
    let load = machine_event(&mut handle).await;
    releases[0].notify_one();
    finish(handle).await;
    assert_eq!(
        load.resources,
        vec![ResourceLoad {
            resource: MachineResource::Memory,
            level: LoadLevel::Near,
            value: 76,
            limit: 80,
        }]
    );

    let invalid = Machine::with(
        FakeMachine::memory(91.0),
        &[("machine.limit_percent", json!("alto"))],
    )
    .await;
    let releases = invalid.script(0);
    let mut handle = invalid.env.start("Trabalhe").await;
    invalid.requested(0);
    let load = machine_event(&mut handle).await;
    releases[0].notify_one();
    finish(handle).await;
    assert_eq!(load, memory(LoadLevel::Above, 91));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_turn_keeps_each_level_change_in_its_transcript_and_the_agent_gets_nothing() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Trabalhando")
        .expect("session/cancel")
        .idle("sess-1", "cancelled")]);
    let executable = fake.executable().display().to_string();
    let env = Env::with(&server, move |options| {
        common::agent::claude_agent_on(options)
            .with_env(move |name| {
                (name == "TRAMA_CLAUDE_ACP_EXECUTABLE").then(|| executable.clone())
            })
            .with_machine_sampler(FakeMachine::memory(95.0))
            .with_setting("machine.interval_ms", 5)
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let mut handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Trabalhe").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let load = machine_event(&mut handle).await;
    assert_eq!(load.resources[0].level, LoadLevel::Above);
    fake.wait_for("session/prompt").await;
    handle.cancel();
    let (_, outcome) = finish(handle).await;

    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    let records: Vec<MachineLoad> = transcript
        .turns
        .iter()
        .flat_map(|record| common::conversation(&record.messages))
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Machine(load) => Some(load.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(records, vec![load]);
    // O agente ACP recebe só o prompt da pessoa, sem a linha do monitor.
    let prompts = fake.params("session/prompt");
    assert_eq!(prompts.len(), 1);
    assert!(!prompts[0].to_string().contains("machine-load"));
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_virtual_workspace_the_disk_is_measured_in_the_folder_of_each_member() {
    let fake = FakeMachine::default();
    fake.set(MachineSample {
        disk_free_gib: Some(12.4),
        cores: 4,
        ..MachineSample::default()
    });
    let machine = Machine::new(fake).await;
    let base = machine.env.dir.path().canonicalize().unwrap();
    let (trama, api) = (base.join("Projects/trama"), base.join("work/api"));
    for member in [&trama, &api] {
        std::fs::create_dir_all(member).unwrap();
    }
    let created = machine
        .env
        .runtime
        .create_virtual_workspace(
            "espalhado",
            &[
                ("trama".to_owned(), trama.clone()),
                ("api".to_owned(), api.clone()),
            ],
        )
        .await
        .unwrap();
    let releases = machine.script(1);
    let mut handle = machine
        .env
        .runtime
        .start_thread_with_primary(created.opened.checkout.id, None, Prompt::text("Trabalhe"))
        .await
        .unwrap();
    machine.requested(0);
    machine_event(&mut handle).await;
    for release in &releases {
        release.notify_one();
    }
    finish(handle).await;

    let folders = machine.machine.folders();
    for member in [&trama, &api] {
        assert!(folders.contains(member), "{folders:?}");
    }
}
