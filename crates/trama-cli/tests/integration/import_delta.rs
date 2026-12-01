//! O `trama import delta --dry-run` (#191): a prévia da importação do Delta sobre o Delta falso
//! do runtime, com a cópia numa pasta temporária do teste e os processos da máquina num arquivo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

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
        output(
            self.cli
                .bare()
                .env("TRAMA_HOME", self.cli.instance())
                .env("TMPDIR", &self.temp)
                .env("TRAMA_DELTA_PROCESSES_FILE", &self.processes)
                .args(["import", "delta"])
                .args(args),
        )
        .await
    }
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().next().is_none()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_dry_run_the_import_is_a_usage_error() {
    let delta = DeltaCli::new();

    let run = delta.import(&[]).await;

    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    assert_eq!(
        stderr(&run),
        "erro: por enquanto o `trama import delta` só mostra a prévia: rode com --dry-run; a \
         gravação no Trama vem no #192\n"
    );
    assert!(stdout(&run).is_empty());
    assert!(delta.delta.calls().is_empty());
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
         Entraria no Trama: 3 threads, com 5 mensagens.\n\
         \x20 th-root  Raiz\n\
         \x20   2 mensagens · Delta · custom-kimi/kimi-for-coding · 2 imagens · 1 comentário\n\
         \x20 th-child  (sem título)\n\
         \x20   2 mensagens · ACP claude-acp · subagente de th-root\n\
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
    assert_eq!(lines[4]["reason"], "unloadable");
    assert_eq!(lines[6]["totals"]["import"], 3);
    assert_eq!(lines[6]["totals"]["skip"], 3);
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
