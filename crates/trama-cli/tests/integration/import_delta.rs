//! O `trama import delta` (#191, #192, #193): a prévia e a gravação da importação do Delta sobre
//! o Delta falso do runtime, com a cópia numa pasta temporária do teste e os processos da máquina
//! num arquivo.

#![cfg(target_os = "macos")]
// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

use trama_runtime::delta_import::CliOutput;

use crate::common::delta::{FakeDelta, Transcript, data_root, responses, snapshot};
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
        Self::with(&responses())
    }

    fn with(responses: &std::collections::BTreeMap<String, CliOutput>) -> Self {
        let cli = Cli::new();
        let real = data_root(cli.dir.path());
        let temp = cli.dir.path().join("tmp");
        fs::create_dir(&temp).unwrap();
        let delta = FakeDelta::new(&cli.dir.path().join("fake"), &real, responses);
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
            "Importação do Delta: 3 importadas, 0 atualizadas, 0 sem mudança e 3 puladas.\n\
             As threads novas entraram no workspace de {}, com a tag \"Delta\".\n\
             \n\
             Importadas:\n\
             \x20 th-root  Raiz\n",
            delta.cli.project().canonicalize().unwrap().display()
        )),
        "{shown}"
    );
    let child = shown.split_once("  th-child  Thread\n").unwrap().1;
    let child: Vec<&str> = child.lines().take(3).collect();
    assert!(child[0].contains(" no Trama: 2 turnos novos, "), "{shown}");
    assert_eq!(
        child[1..],
        [
            "    agente ACP claude-acp do Delta: continua no Claude Agent, numa sessão nova",
            "    subagente de th-root no Trama (ligada agora)",
        ],
        "{shown}"
    );
    assert!(
        shown.contains("fica de fora: 2 imagem(ns) sem os bytes na cópia do banco"),
        "{shown}"
    );
    assert!(
        shown.contains("\nAs imagens ficaram de fora: não foi possível ler as imagens em "),
        "{shown}"
    );
    assert!(shown.contains("  th-fork  Fork (arquivada)\n"), "{shown}");
    assert!(
        shown.contains("    fork de th-root no Trama (ligada agora)\n"),
        "{shown}"
    );
    assert!(
        shown.contains("\n2 filhas ligadas às mães nesta importação.\n"),
        "{shown}"
    );
    assert!(
        shown.contains("1 comentário(s) que o Delta não exportou inteiro(s)"),
        "{shown}"
    );
    assert!(shown.contains("\nO import não traz:\n"), "{shown}");
    assert_eq!(snapshot(&delta.real), before);
    assert!(is_empty(&delta.temp));
    let db = delta.cli.db();
    let threads = db.thread_tags().unwrap();
    assert_eq!(threads.tags.len(), 1);
    assert_eq!(threads.tags[0].name, "Delta");
    assert_eq!(threads.applied.len(), 3);

    let again = delta.import(&["--json"]).await;

    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    let lines: Vec<Value> = stdout(&again)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[0]["thread"], "th-root");
    assert_eq!(lines[0]["status"], "unchanged");
    assert_eq!(lines[1]["status"], "unchanged");
    assert_eq!(lines[1]["acp"]["trama_agent"], "claude-agent");
    assert_eq!(lines[6]["totals"]["unchanged"], 3);
    assert_eq!(lines[6]["totals"]["links"], 2);
    assert_eq!(lines[6]["totals"]["linked"], 0);
    assert_eq!(lines[1]["parent"]["linked"], "unchanged");
    assert_eq!(lines[6]["totals"]["skipped"], 3);
    assert_eq!(lines[6]["dry_run"], false);
    assert_eq!(delta.cli.db().thread_tags().unwrap().tags.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_dry_run_prints_what_enters_and_what_stays_out() {
    let delta = DeltaCli::new();
    let before = snapshot(&delta.real);

    let run = delta.import(&["--dry-run"]).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let output = stdout(&run);
    let (summary, rest) = output
        .split_once("\nAs imagens ficaram de fora: não foi possível ler as imagens em ")
        .unwrap();
    let (_, tail) = rest.split_once('\n').unwrap();
    assert_eq!(
        format!("{summary}{tail}"),
        "Prévia da importação do Delta: nada foi gravado no Trama.\n\
         \n\
         Entraria no Trama: 3 threads, com 5 mensagens.\n\
         \x20 th-root  Raiz\n\
         \x20   2 mensagens · Delta · custom-kimi/kimi-for-coding\n\
         \x20   fica de fora: 2 imagem(ns) sem os bytes na cópia do banco, 1 comentário(s) que o Delta não exportou inteiro(s)\n\
         \x20 th-child  (sem título)\n\
         \x20   2 mensagens · ACP claude-acp · claude-agent/default · subagente de th-root\n\
         \x20   agente ACP claude-acp do Delta: continua no Claude Agent, numa sessão nova\n\
         \x20 th-fork  Fork (arquivada)\n\
         \x20   1 mensagem · Delta · fork de th-root\n\
         \n\
         Fica de fora: 3 threads.\n\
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
    assert_eq!(lines[0]["images"], 0);
    assert_eq!(lines[0]["left_out"]["images"]["missing"], 2);
    assert_eq!(lines[1]["acp"]["trama_agent"], "claude-agent");
    assert_eq!(
        lines[1]["model"],
        json!({"provider": "claude-agent", "model": "default"})
    );
    assert_eq!(lines[4]["reason"], "unloadable");
    assert_eq!(lines[6]["totals"]["import"], 3);
    assert_eq!(lines[6]["totals"]["skip"], 3);
    assert!(lines[6]["images_error"].is_string());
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

/// Um PNG sintético: a assinatura e alguns bytes.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRsintetico";

/// Troca o banco da conta por um `SQLite` de verdade em WAL, com a linha da imagem só no WAL,
/// como o Delta deixa o banco enquanto está aberto.
fn blob_database(real: &Path, scratch: &Path) {
    fs::create_dir_all(scratch).unwrap();
    let conn = rusqlite::Connection::open(scratch.join("data.sqlite")).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute_batch(
        "CREATE TABLE local_history_blobs (history_key TEXT NOT NULL, oid TEXT NOT NULL,
         contents BLOB, pending_upload INTEGER NOT NULL DEFAULT 0);",
    )
    .unwrap();
    conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    conn.execute(
        "INSERT INTO local_history_blobs (history_key, oid, contents) VALUES ('h', '0a1b', ?1)",
        [PNG],
    )
    .unwrap();
    let account = real.join("user_abc");
    for file in ["data.sqlite", "data.sqlite-wal", "data.sqlite-shm"] {
        fs::copy(scratch.join(file), account.join(file)).unwrap();
    }
    drop(conn);
}

/// Os arquivos abaixo de `dir` com o conteúdo `bytes`.
fn files_with(dir: &Path, bytes: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if fs::read(&path).is_ok_and(|read| read == bytes) {
                found.push(path);
            }
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_reads_the_images_from_the_copy_through_the_wal() {
    let mut responses = responses();
    let mut thread = Transcript::new();
    thread
        .user("Veja ![tela](delta-img://1)", 1_764_000_000_000)
        .turn(1_764_000_001_000, Some(1_764_000_002_000), "ag1")
        .prose("Vi a tela.");
    responses.insert(
        "thread data th-root --json".to_owned(),
        CliOutput::Success(
            thread
                .data(&json!({
                    "harness_selection": "Delta",
                    "image_blobs": [
                        {"key": "delta-img://1", "value": {"oid": "0A1B"}},
                        {"key": "delta-img://2", "value": "2c3d"}
                    ]
                }))
                .to_string(),
        ),
    );
    let delta = DeltaCli::with(&responses);
    blob_database(&delta.real, &delta.cli.dir.path().join("rascunho"));
    let before = snapshot(&delta.real);

    let run = delta.import(&["--json"]).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let lines: Vec<Value> = stdout(&run)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["thread"], "th-root");
    assert_eq!(lines[0]["status"], "imported");
    assert_eq!(lines[0]["images"], 1);
    assert_eq!(lines[0]["left_out"]["images"]["missing"], 1);
    let totals = &lines.last().unwrap();
    assert_eq!(totals["totals"]["images"], 1);
    assert_eq!(totals["images_error"], Value::Null);
    assert_eq!(snapshot(&delta.real), before);
    assert!(is_empty(&delta.temp));
    assert_eq!(files_with(&delta.cli.instance(), PNG).len(), 1);
    let thread: trama_core::ThreadId = lines[0]["trama_thread"].as_str().unwrap().parse().unwrap();
    let transcript = delta.cli.db().load_transcript(thread).unwrap();
    let person = &transcript.turns[0].messages[0];
    assert!(
        matches!(
            person.content.as_slice(),
            [trama_core::ContentBlock::Text { text }, trama_core::ContentBlock::Image(_)]
                if text == "Veja "
        ),
        "{:?}",
        person.content
    );

    let again = delta.import(&["--json"]).await;

    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    let again: Value = serde_json::from_str(stdout(&again).lines().next().unwrap()).unwrap();
    assert_eq!(again["status"], "unchanged");
    assert_eq!(delta.cli.db().load_transcript(thread).unwrap(), transcript);
}
