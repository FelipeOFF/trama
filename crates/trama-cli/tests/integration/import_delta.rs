//! O `trama import delta` (#191, #192): a prévia e a gravação da importação do Delta sobre o
//! Delta falso do runtime, com a cópia numa pasta temporária do teste e os processos da máquina
//! num arquivo.

#![cfg(target_os = "macos")]
// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

use crate::common::delta::{FakeDelta, data_root, responses, snapshot};
use crate::common::{Cli, output, stderr, stdout};

/// A instância com as settings do Delta falso, a pasta temporária e o arquivo dos processos.
struct DeltaCli {
    cli: Cli,
    real: PathBuf,
    temp: PathBuf,
    processes: PathBuf,
    delta: FakeDelta,
}

impl DeltaCli {
    fn new() -> Self {
        let cli = Cli::new();
        let real = data_root(cli.dir.path());
        let temp = cli.dir.path().join("tmp");
        fs::create_dir(&temp).unwrap();
        let delta = FakeDelta::new(&cli.dir.path().join("fake"), &real, &responses());
        fs::create_dir_all(cli.instance()).unwrap();
        fs::write(
            cli.instance().join("settings.json"),
            json!({"import": {"delta": {
                "executable": delta.executable,
                "data_dir": real,
            }}})
            .to_string(),
        )
        .unwrap();
        let processes = cli.dir.path().join("processos.json");
        fs::write(&processes, "[]").unwrap();
        Self {
            cli,
            real,
            temp,
            processes,
            delta,
        }
    }

    async fn import(&self, args: &[&str]) -> std::process::Output {
        output(self.command().args(args)).await
    }

    fn command(&self) -> tokio::process::Command {
        let mut command = self.cli.bare();
        command
            .env("TRAMA_HOME", self.cli.instance())
            .env("TMPDIR", &self.temp)
            .env("TRAMA_DELTA_PROCESSES_FILE", &self.processes)
            .args(["import", "delta"]);
        command
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ctrl_c_stops_the_cli_and_removes_the_copy() {
    let delta = DeltaCli::new();
    let ready = delta.cli.dir.path().join("delta-ready");
    fs::write(
        &delta.delta.executable,
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > \"$FAKE_READY\"\nexec /bin/sleep 120\n",
    )
    .unwrap();
    let child = delta
        .command()
        .arg("--dry-run")
        .env("FAKE_READY", &ready)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let trama_pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
        .unwrap();
    let deadline = Duration::from_secs(30);
    let delta_pid = tokio::time::timeout(deadline, async {
        loop {
            if let Ok(contents) = fs::read_to_string(&ready)
                && let Ok(pid) = contents.trim().parse()
                && let Some(pid) = rustix::process::Pid::from_raw(pid)
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(!is_empty(&delta.temp));
    rustix::process::kill_process(trama_pid, rustix::process::Signal::INT).unwrap();
    let run = tokio::time::timeout(deadline, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    assert!(stderr(&run).contains("a importação do Delta foi interrompida"));
    assert!(stdout(&run).is_empty());
    assert!(is_empty(&delta.temp));
    assert_eq!(
        rustix::process::test_kill_process(delta_pid),
        Err(rustix::io::Errno::SRCH)
    );
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().next().is_none()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_writes_the_delta_threads_into_the_current_workspace() {
    let delta = DeltaCli::new();
    let before = snapshot(&delta.real);

    let run = delta.import(&[]).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let shown = stdout(&run);
    assert!(
        shown.starts_with(&format!(
            "Importação do Delta: 2 importadas, 0 atualizadas, 0 sem mudança e 4 puladas.\n\
             As threads novas entraram no workspace de {}, com a tag \"Delta\".\n\
             \n\
             Importadas:\n\
             \x20 th-root  Raiz\n",
            delta.cli.project().canonicalize().unwrap().display()
        )),
        "{shown}"
    );
    assert!(
        shown.contains(
            "  th-child  (sem título)\n    thread do agente ACP claude-acp: a importação dela vem \
             no #194\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains("fica de fora: 2 imagem(ns), no #193, 1 comentário(s), no #193"),
        "{shown}"
    );
    assert!(shown.contains("  th-fork  Fork (arquivada)\n"), "{shown}");
    assert!(
        shown.contains("a ligação de fork com th-root, no #195"),
        "{shown}"
    );
    assert!(shown.contains("\nO import não traz:\n"), "{shown}");
    assert_eq!(snapshot(&delta.real), before);
    assert!(is_empty(&delta.temp));
    let db = delta.cli.db();
    let threads = db.thread_tags().unwrap();
    assert_eq!(threads.tags.len(), 1);
    assert_eq!(threads.tags[0].name, "Delta");
    assert_eq!(threads.applied.len(), 2);

    let again = delta.import(&["--json"]).await;

    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    let lines: Vec<Value> = stdout(&again)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[0]["thread"], "th-root");
    assert_eq!(lines[0]["status"], "unchanged");
    assert_eq!(lines[1]["reason"], "acp");
    assert_eq!(lines[6]["totals"]["unchanged"], 2);
    assert_eq!(lines[6]["totals"]["skipped"], 4);
    assert_eq!(lines[6]["dry_run"], false);
    assert_eq!(delta.cli.db().thread_tags().unwrap().tags.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_dry_run_prints_what_enters_and_what_stays_out() {
    let delta = DeltaCli::new();
    let before = snapshot(&delta.real);

    let run = delta.import(&["--dry-run"]).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(
        stdout(&run),
        "Prévia da importação do Delta: nada foi gravado no Trama.\n\
         \n\
         Entraria no Trama: 2 threads, com 3 mensagens.\n\
         \x20 th-root  Raiz\n\
         \x20   2 mensagens · Delta · custom-kimi/kimi-for-coding · 2 imagens · 1 comentário\n\
         \x20 th-fork  Fork (arquivada)\n\
         \x20   1 mensagem · Delta · fork de th-root\n\
         \n\
         Fica de fora: 4 threads.\n\
         \x20 th-child  (sem título)\n\
         \x20   thread do agente ACP claude-acp: a importação dela vem no #194\n\
         \x20 th-empty  Vazia\n\
         \x20   thread vazia, sem mensagens\n\
         \x20 th-broken  Quebrada\n\
         \x20   o Delta não carrega a thread: Error: history 0f3a9c holds no deltas for timeline 7b2c41\n\
         \x20 th-odd  Estranha\n\
         \x20   o Delta não leu a thread: Error: IPC connection reset by delta-app\n\
         \n\
         O import não traz:\n\
         \x20 - uso e custo: o Delta só guarda o agregado diário, e inventar registros quebraria o tracking_since\n\
         \x20 - colaboradores e share: dependem da conta e do servidor do Delta\n\
         \x20 - versões de worktree: as worktrees do Delta não vêm na cópia\n\
         \x20 - notas de código: o Trama não tem onde guardá-las\n\
         \x20 - timelines e reverts: entra só a linha do tempo atual de cada thread\n\
         \x20 - segredos redigidos: o Delta não exporta o valor redigido\n\
         \x20 - drafts: o rascunho do compositor não é uma mensagem enviada\n"
    );
    assert_eq!(snapshot(&delta.real), before);
    assert!(delta.delta.probes().iter().all(|probe| probe == "lock"));
    assert!(is_empty(&delta.temp));
    assert!(!delta.cli.instance().join("trama.db").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_json_has_one_line_per_thread_and_one_with_the_totals() {
    let delta = DeltaCli::new();

    let run = delta.import(&["--dry-run", "--json"]).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let lines: Vec<Value> = stdout(&run)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[0]["thread"], "th-root");
    assert_eq!(lines[0]["status"], "import");
    assert_eq!(lines[4]["reason"], "unloadable");
    assert_eq!(lines[6]["totals"]["import"], 2);
    assert_eq!(lines[6]["totals"]["skip"], 4);
    assert_eq!(lines[6]["dry_run"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_delta_open_it_fails_without_copying() {
    let delta = DeltaCli::new();
    fs::write(
        &delta.processes,
        json!([{"pid": 4242, "exe": "/Applications/Delta.app/Contents/MacOS/delta-app", "cmd": ["delta-app"]}])
            .to_string(),
    )
    .unwrap();

    let run = delta.import(&["--dry-run"]).await;

    assert_eq!(run.status.code(), Some(1));
    assert_eq!(
        stderr(&run),
        format!(
            "erro: o Delta está aberto sobre {} (processo 4242): feche o Delta e rode de novo; \
             nada foi copiado\n",
            delta.real.canonicalize().unwrap().display()
        )
    );
    assert!(stdout(&run).is_empty());
    assert!(is_empty(&delta.temp));
    assert!(delta.delta.calls().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_data_folder_is_an_error() {
    let delta = DeltaCli::new();
    fs::remove_dir_all(&delta.real).unwrap();

    let run = delta.import(&["--dry-run"]).await;

    assert_eq!(run.status.code(), Some(1));
    assert!(
        stderr(&run).starts_with(&format!(
            "erro: não foi possível ler os dados do Delta em {}: ",
            delta.real.display()
        )),
        "{}",
        stderr(&run)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_settings_are_an_error() {
    let delta = DeltaCli::new();
    fs::write(
        delta.cli.instance().join("settings.json"),
        json!({"import": {"delta": {"executable": "relativo/delta"}}}).to_string(),
    )
    .unwrap();

    let run = delta.import(&["--dry-run"]).await;

    assert_eq!(run.status.code(), Some(1));
    assert!(
        stderr(&run).contains("import.delta.executable"),
        "{}",
        stderr(&run)
    );
    assert!(delta.delta.calls().is_empty());
}
