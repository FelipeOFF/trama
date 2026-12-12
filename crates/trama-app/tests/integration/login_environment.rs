//! The login shell's environment for the app the Dock or the Finder opens (#157, #211), with a
//! fake shell in the test's folder, never the person's.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use trama_app::login_environment::{LOGIN_ENVIRONMENT_MARK, adopt, plan, wanted};

/// Long enough for a loaded machine: the tests that wait for the shell never reach it.
const PATIENCE: Duration = Duration::from_secs(60);

/// A value only the fake shell knows, as an API key exported in the `.zshrc`.
const SECRET: &str = "sk-fake-login-shell-key";

fn fake_shell(dir: &Path, script: &str) -> PathBuf {
    let shell = dir.join("fake-shell");
    std::fs::write(
        &shell,
        format!("#!/bin/sh\ntouch \"$(dirname \"$0\")/ran\"\n{script}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    shell
}

/// A shell whose profile exports `FAKE_API_KEY` and a `PATH` of its own and writes noise, then
/// runs the app's command.
fn profile_shell(dir: &Path) -> PathBuf {
    fake_shell(
        dir,
        &format!(
            "echo 'noise from the profile'\n\
             export FAKE_API_KEY={SECRET}\n\
             export PATH=/opt/fake/bin:/usr/bin:/bin\n\
             export SHLVL=7\n\
             exec /bin/sh -c \"$4\""
        ),
    )
}

fn os(map: &BTreeMap<OsString, OsString>, key: &str) -> Option<String> {
    map.get(&OsString::from(key))
        .map(|value| value.to_string_lossy().into_owned())
}

#[test]
fn only_the_app_outside_a_terminal_takes_the_login_environment_and_only_once() {
    assert!(wanted(false, false));
    assert!(
        !wanted(true, false),
        "a terminal already gave its environment"
    );
    assert!(
        !wanted(false, true),
        "the app already started again with it"
    );
}

#[test]
fn outside_a_terminal_the_app_takes_every_variable_the_login_shell_sets_up() {
    let dir = tempfile::tempdir().unwrap();
    let shell = profile_shell(dir.path());

    let changes = plan(false, false, &shell, PATIENCE).expect("the app starts again");

    assert_eq!(os(&changes, "FAKE_API_KEY").as_deref(), Some(SECRET));
    assert_eq!(
        os(&changes, "PATH").as_deref(),
        Some("/opt/fake/bin:/usr/bin:/bin")
    );
    assert_eq!(
        os(&changes, "PWD"),
        std::env::var("HOME").ok(),
        "the shell prints it from the person's folder, as in the reference"
    );
    assert_eq!(
        os(&changes, "SHLVL"),
        None,
        "the shell's own depth stays out, as in the reference"
    );
    assert_eq!(
        os(&changes, "HOME"),
        None,
        "a variable the app already has with the same value is no change"
    );
}

#[test]
fn from_a_terminal_or_once_started_again_the_shell_does_not_even_run() {
    for (from_terminal, relaunched) in [(true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let shell = profile_shell(dir.path());

        assert_eq!(plan(from_terminal, relaunched, &shell, PATIENCE), None);
        assert!(!dir.path().join("ran").exists());
    }
}

/// The events the code under test logs, as `level message fields` lines.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<String>>);

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        write!(self.0, " {}={value:?}", field.name()).unwrap();
    }
}

impl tracing::Subscriber for Logs {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        let line = format!("{}{}\n", event.metadata().level(), fields.0);
        self.0.lock().unwrap().push_str(&line);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

fn logged_plan(shell: &Path, patience: Duration) -> (Option<BTreeMap<OsString, OsString>>, String) {
    let logs = Logs::default();
    let changes =
        tracing::subscriber::with_default(logs.clone(), || plan(false, false, shell, patience));
    let lines = logs.0.lock().unwrap().clone();
    (changes, lines)
}

#[test]
fn a_shell_that_fails_leaves_the_environment_as_it_is_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(dir.path(), &format!("echo FAKE_API_KEY={SECRET}\nexit 3"));

    let (changes, logs) = logged_plan(&shell, PATIENCE);

    assert_eq!(changes, None);
    assert!(logs.starts_with("WARN"), "{logs}");
    assert!(logs.contains("login shell"), "{logs}");
    assert!(
        !logs.contains(SECRET),
        "no value of the environment is logged"
    );
}

#[test]
fn a_shell_that_takes_too_long_does_not_hold_the_opening() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(dir.path(), "exec sleep 600");

    let (changes, logs) = logged_plan(&shell, Duration::ZERO);

    assert_eq!(changes, None);
    assert!(logs.starts_with("WARN"), "{logs}");
    assert!(logs.contains("ele não respondeu"), "{logs}");
}

#[test]
fn dock_startup_preserves_arguments_and_marks_the_relaunch_without_running_it() {
    const PROBE: &str = "TRAMA_TEST_LOGIN_ENVIRONMENT_PROBE";
    const TEST: &str = "login_environment::dock_startup_preserves_arguments_and_marks_the_relaunch_without_running_it";

    if std::env::var_os(PROBE).is_some() {
        let logs = Logs::default();
        let mut prepared = false;
        tracing::subscriber::with_default(logs.clone(), || {
            adopt(|command| {
                prepared = true;
                assert_eq!(command.get_program(), std::env::current_exe().unwrap());
                assert_eq!(
                    command.get_args().collect::<Vec<_>>(),
                    std::env::args_os().skip(1).collect::<Vec<_>>(),
                );
                assert!(command.get_envs().any(|(key, value)| {
                    key == LOGIN_ENVIRONMENT_MARK && value == Some(std::ffi::OsStr::new("1"))
                }));
                assert!(command.get_envs().any(|(key, value)| {
                    key == "FAKE_API_KEY" && value == Some(std::ffi::OsStr::new(SECRET))
                }));
                std::io::ErrorKind::PermissionDenied.into()
            });
        });
        assert!(prepared);
        let logs = logs.0.lock().unwrap().clone();
        assert!(logs.contains("did not start again"));
        assert!(!logs.contains(SECRET));
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let shell = profile_shell(dir.path());
    let instance = dir.path().join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    std::fs::write(
        instance.join("settings.json"),
        r#"{"login_shell": {"timeout": 60}}"#,
    )
    .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST])
        .stdin(Stdio::null())
        .env(PROBE, "1")
        .env("SHELL", shell)
        .env("TRAMA_HOME", instance)
        .env_remove(LOGIN_ENVIRONMENT_MARK)
        .env_remove("FAKE_API_KEY")
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}
