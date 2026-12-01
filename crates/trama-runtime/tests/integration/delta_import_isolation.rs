//! O isolamento da importação do Delta (#191, L132): a cópia por clone sem o `acp/` e as
//! worktrees, o CLI do Delta no `sandbox-exec` de verdade, com um executável falso, e a pasta
//! temporária apagada no fim, inclusive num erro.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use trama_runtime::delta_import::{
    CliOutput, DeltaCli, DeltaImportError, DeltaImportSettings, Outcome, ProcessInfo, SANDBOX_EXEC,
    SandboxedDelta, SkipReason, StagedCopy, dry_run_with,
};

use crate::common::delta::{FakeDelta, UNLOADABLE, data_root, responses, snapshot};

/// Os arquivos abaixo de `dir`, relativos a ele, em ordem.
fn tree_of(dir: &Path) -> Vec<String> {
    let mut files: Vec<String> = snapshot(dir)
        .into_keys()
        .map(|path| path.strip_prefix(dir).unwrap().display().to_string())
        .collect();
    files.sort();
    files
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().next().is_none()
}

#[test]
fn the_copy_has_the_root_files_and_the_account_without_acp_and_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let real = data_root(dir.path());
    let temp = dir.path().join("tmp");
    fs::create_dir(&temp).unwrap();
    let before = snapshot(&real);

    let staged = StagedCopy::create_in(&real, &temp).unwrap();

    assert_eq!(
        tree_of(staged.root()),
        [
            "current-user",
            "installation_record.json",
            "settings.json",
            "system_id",
            "user_abc",
            "user_abc/data.sqlite",
            "user_abc/data.sqlite-shm",
            "user_abc/data.sqlite-wal",
            "user_abc/settings.json",
        ]
    );
    assert_eq!(
        fs::read_to_string(staged.account_dir().join("data.sqlite")).unwrap(),
        "banco"
    );
    assert!(staged.root().starts_with(temp.canonicalize().unwrap()));
    assert!(!staged.output_dir().starts_with(staged.root()));
    assert_eq!(snapshot(&real), before);
    let copy = staged.root().to_path_buf();
    drop(staged);
    assert!(!copy.exists());
    assert!(is_empty(&temp));
}

#[test]
fn the_optional_files_may_be_missing() {
    let dir = tempfile::tempdir().unwrap();
    let real = data_root(dir.path());
    for file in [
        "system_id",
        "installation_record.json",
        "user_abc/data.sqlite-wal",
    ] {
        fs::remove_file(real.join(file)).unwrap();
    }

    let staged = StagedCopy::create_in(&real, dir.path()).unwrap();

    assert!(!staged.root().join("system_id").exists());
    assert!(staged.account_dir().join("data.sqlite-shm").exists());
}

#[test]
fn a_root_without_an_account_is_refused_and_nothing_stays_behind() {
    let dir = tempfile::tempdir().unwrap();
    let real = data_root(dir.path());
    let temp = dir.path().join("tmp");
    fs::create_dir(&temp).unwrap();

    fs::write(real.join("current-user"), "../user_abc").unwrap();
    let refused = StagedCopy::create_in(&real, &temp).unwrap_err();
    assert!(
        matches!(refused, DeltaImportError::Account { .. }),
        "{refused}"
    );

    fs::write(real.join("current-user"), "user_missing").unwrap();
    assert!(matches!(
        StagedCopy::create_in(&real, &temp),
        Err(DeltaImportError::Account { .. })
    ));

    fs::write(real.join("current-user"), "user_abc").unwrap();
    fs::remove_file(real.join("user_abc/data.sqlite")).unwrap();
    let error = StagedCopy::create_in(&real, &temp).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "{} não aponta uma conta do Delta com o data.sqlite",
            real.join("user_abc/data.sqlite").display()
        )
    );
    assert!(is_empty(&temp));

    fs::remove_file(real.join("current-user")).unwrap();
    assert!(matches!(
        StagedCopy::create_in(&real, &temp),
        Err(DeltaImportError::DataDir { .. })
    ));
    assert!(is_empty(&temp));
}

#[test]
fn an_unreadable_file_stops_the_copy_and_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let real = data_root(dir.path());
    let temp = dir.path().join("tmp");
    fs::create_dir(&temp).unwrap();
    // Uma pasta no lugar de um arquivo não pode ser copiada.
    fs::remove_file(real.join("settings.json")).unwrap();
    fs::create_dir(real.join("settings.json")).unwrap();

    let error = StagedCopy::create_in(&real, &temp).unwrap_err();

    assert!(matches!(error, DeltaImportError::Copy { .. }), "{error}");
    assert!(is_empty(&temp));
    assert!(matches!(
        StagedCopy::create_in(&real, &dir.path().join("sem-pasta")),
        Err(DeltaImportError::Copy { .. })
    ));
}

#[test]
fn the_sandboxed_command_runs_the_cli_on_the_copy() {
    let delta = SandboxedDelta::new(
        Path::new("/Applications/Delta.app/Contents/MacOS/delta"),
        Path::new("/tmp/copia/delta"),
        Path::new("/tmp/copia/out"),
        Path::new("/dados/delta"),
    )
    .unwrap();

    let command = delta.command(&["thread", "list", "--json"]);

    assert_eq!(command.get_program(), SANDBOX_EXEC);
    let args: Vec<&std::ffi::OsStr> = command.get_args().collect();
    assert_eq!(args[0], "-p");
    assert!(
        args[1]
            .to_str()
            .unwrap()
            .contains("(deny file-write* (subpath \"/dados/delta\"))")
    );
    assert_eq!(
        args[2..],
        [
            "/Applications/Delta.app/Contents/MacOS/delta",
            "--database-dir",
            "/tmp/copia/delta",
            "thread",
            "list",
            "--json"
        ]
    );
    let removed: Vec<_> = command
        .get_envs()
        .filter(|(_, value)| value.is_none())
        .map(|(name, _)| name.to_owned())
        .collect();
    assert_eq!(
        removed,
        [
            OsString::from("DELTA_CLI_DATABASE_DIR"),
            OsString::from("DELTA_CURRENT_THREAD_ID")
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_data_folder_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStrExt;

    let root = Path::new(std::ffi::OsStr::from_bytes(b"/dados/\xff"));

    let error =
        SandboxedDelta::new(Path::new("/d"), Path::new("/c"), Path::new("/o"), root).unwrap_err();

    assert!(matches!(error, DeltaImportError::NonUtf8 { .. }), "{error}");
}

/// Uma pasta de dados do Delta, o executável falso e a pasta temporária do teste.
struct Fixture {
    _dir: tempfile::TempDir,
    real: PathBuf,
    temp: PathBuf,
    delta: FakeDelta,
    settings: DeltaImportSettings,
}

fn fixture(responses: &std::collections::BTreeMap<String, CliOutput>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let real = data_root(dir.path());
    let temp = dir.path().join("tmp");
    fs::create_dir(&temp).unwrap();
    let delta = FakeDelta::new(&dir.path().join("fake"), &real, responses);
    let settings = DeltaImportSettings {
        executable: delta.executable.clone(),
        data_dir: real.clone(),
    };
    Fixture {
        _dir: dir,
        real,
        temp,
        delta,
        settings,
    }
}

#[test]
fn the_dry_run_reads_the_copy_in_the_sandbox_and_leaves_the_original_as_it_was() {
    let fixture = fixture(&responses());
    let before = snapshot(&fixture.real);

    let report = dry_run_with(&fixture.settings, &[], &fixture.temp).unwrap();

    let ids: Vec<(&str, bool)> = report
        .entries
        .iter()
        .map(|entry| {
            (
                entry.id.as_str(),
                matches!(entry.outcome, Outcome::Import(_)),
            )
        })
        .collect();
    assert_eq!(
        ids,
        [
            ("th-root", true),
            ("th-child", true),
            ("th-fork", true),
            ("th-empty", false),
            ("th-broken", false),
            ("th-odd", false)
        ]
    );
    assert_eq!(
        report.entries[4].outcome,
        Outcome::Skip(SkipReason::Unloadable(UNLOADABLE.to_owned()))
    );
    // O sandbox nega a escrita na pasta original e deixa a do lock de instalação.
    let probes = fixture.delta.probes();
    assert!(!probes.is_empty());
    assert!(probes.iter().all(|probe| probe == "lock"), "{probes:?}");
    assert!(!fixture.real.join("escrito-pelo-delta").exists());
    assert_eq!(snapshot(&fixture.real), before);
    // Cada chamada leva a cópia, que sai no fim.
    let calls = fixture.delta.calls();
    assert_eq!(calls[0].split(' ').nth(2), Some("thread"));
    let copy = PathBuf::from(calls[0].split(' ').nth(1).unwrap());
    assert!(copy.starts_with(fixture.temp.canonicalize().unwrap()));
    assert!(
        calls
            .iter()
            .all(|call| call.contains(copy.to_str().unwrap()))
    );
    assert!(!copy.exists());
    assert!(is_empty(&fixture.temp));
}

#[test]
fn a_failed_dry_run_also_removes_the_copy() {
    let mut responses = responses();
    responses.insert(
        "thread list --json".to_owned(),
        CliOutput::Failure("Error: NoActiveDatabase".to_owned()),
    );
    let fixture = fixture(&responses);

    let error = dry_run_with(&fixture.settings, &[], &fixture.temp).unwrap_err();

    assert!(matches!(error, DeltaImportError::List { .. }), "{error}");
    assert_eq!(fixture.delta.calls().len(), 1);
    assert!(is_empty(&fixture.temp));
}

#[test]
fn with_the_delta_open_nothing_is_copied_and_the_cli_does_not_run() {
    let fixture = fixture(&responses());
    let open = ProcessInfo {
        pid: 4242,
        exe: Some(PathBuf::from(
            "/Applications/Delta.app/Contents/MacOS/delta-app",
        )),
        cmd: vec![OsString::from("delta-app")],
    };

    let error = dry_run_with(&fixture.settings, &[open], &fixture.temp).unwrap_err();

    let root = fixture.real.canonicalize().unwrap();
    assert!(
        matches!(&error, DeltaImportError::DeltaOpen { root: open_root, pid: 4242 } if *open_root == root),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "o Delta está aberto sobre {} (processo 4242): feche o Delta e rode de novo; nada foi copiado",
            root.display()
        )
    );
    assert!(is_empty(&fixture.temp));
    assert!(fixture.delta.calls().is_empty());
}

#[test]
fn a_missing_data_folder_or_executable_is_an_error() {
    let mut fixture = fixture(&responses());

    fixture.settings.executable = fixture.temp.join("sem-delta");
    let missing_cli = dry_run_with(&fixture.settings, &[], &fixture.temp).unwrap_err();
    assert!(
        matches!(missing_cli, DeltaImportError::List { .. }),
        "{missing_cli}"
    );
    assert!(is_empty(&fixture.temp));

    fixture.settings.data_dir = fixture.real.join("nao-existe");
    let missing_root = dry_run_with(&fixture.settings, &[], &fixture.temp).unwrap_err();
    assert!(
        matches!(missing_root, DeltaImportError::DataDir { .. }),
        "{missing_root}"
    );
}

#[test]
fn a_cli_that_exits_without_a_message_reports_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    fs::create_dir(&out).unwrap();
    let script = dir.path().join("delta");
    fs::write(&script, "#!/bin/sh\nexit 3\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let delta = SandboxedDelta::new(&script, dir.path(), &out, &dir.path().join("real")).unwrap();

    assert_eq!(
        delta.run(&["thread", "list", "--json"]).unwrap(),
        CliOutput::Failure("o CLI do Delta saiu com o código 3".to_owned())
    );
    let gone =
        SandboxedDelta::new(&script, dir.path(), &dir.path().join("sem-out"), dir.path()).unwrap();
    assert!(matches!(
        gone.run(&["thread"]),
        Err(DeltaImportError::Spawn { .. })
    ));
}
