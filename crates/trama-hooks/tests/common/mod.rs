//! A bancada dos testes do motor: scripts de hook numa pasta temporária, que respondem por
//! roteiro (código, stdout, stderr, espera), e o disparo de um bloco `hooks` pela API do motor.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use trama_core::{HookEvent, HookNotice, HookNoticeKind};
use trama_hooks::{Engine, Firing, Hook, Outcome, Session, parse};

/// O que um script de hook responde.
#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    /// Quantos segundos ele espera antes de responder.
    pub sleep: f64,
    /// O arquivo que ele espera aparecer antes de responder, para o teste liberar o hook.
    pub gate: Option<PathBuf>,
}

impl Answer {
    pub fn code(code: i32) -> Self {
        Self {
            code,
            ..Self::default()
        }
    }

    pub fn json(value: &Value) -> Self {
        Self::code(0).stdout(&value.to_string())
    }

    #[must_use]
    pub fn stdout(mut self, text: &str) -> Self {
        text.clone_into(&mut self.stdout);
        self
    }

    #[must_use]
    pub fn stderr(mut self, text: &str) -> Self {
        text.clone_into(&mut self.stderr);
        self
    }

    #[must_use]
    pub const fn sleep(mut self, seconds: f64) -> Self {
        self.sleep = seconds;
        self
    }

    /// Só responde depois que o arquivo `gate` existir.
    #[must_use]
    pub fn until(mut self, gate: &Path) -> Self {
        self.gate = Some(gate.to_path_buf());
        self
    }
}

/// A pasta dos scripts, o checkout e o motor.
pub struct Bench {
    dir: TempDir,
    pub engine: Engine,
    scripts: AtomicUsize,
}

impl Bench {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("checkout")).unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        let environment: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
            ("HOME".into(), dir.path().join("home").into_os_string()),
        ];
        Self {
            engine: Engine::new(environment),
            dir,
            scripts: AtomicUsize::new(0),
        }
    }

    /// A raiz do checkout.
    pub fn root(&self) -> PathBuf {
        self.dir.path().join("checkout")
    }

    /// O HOME dos hooks.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// Um caminho na pasta da bancada.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// A sessão da thread `thread`, no checkout.
    pub fn session(&self) -> Session {
        Session::new("thread", self.root())
    }

    /// Um script que grava o stdin num arquivo próprio, espera e responde.
    pub fn script(&self, answer: &Answer) -> String {
        let number = self.scripts.fetch_add(1, Ordering::Relaxed);
        let base = self.path(&format!("hook-{number}"));
        fs::write(base.with_extension("out"), &answer.stdout).unwrap();
        fs::write(base.with_extension("err"), &answer.stderr).unwrap();
        let script = base.with_extension("sh");
        let gate = answer.gate.as_ref().map_or_else(String::new, |gate| {
            format!("while [ ! -e '{}' ]; do sleep 0.05; done\n", gate.display())
        });
        fs::write(
            &script,
            format!(
                "#!/bin/bash\ncat > '{input}'\n{gate}sleep {sleep}\ncat '{out}'\ncat '{err}' >&2\nexit {code}\n",
                input = base.with_extension("in").display(),
                sleep = answer.sleep,
                out = base.with_extension("out").display(),
                err = base.with_extension("err").display(),
                code = answer.code,
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        // O bash lê o script em vez de executá-lo: no macOS, a primeira execução de um arquivo
        // novo espera a varredura do XProtect, que sob carga passa do prazo de 10 s de alguns
        // eventos.
        format!("bash '{}'", script.display())
    }

    /// O stdin que o script de número `number` recebeu, se ele rodou.
    pub fn received(&self, number: usize) -> Option<Value> {
        let text = fs::read_to_string(self.path(&format!("hook-{number}.in"))).ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }

    /// Dispara o evento com os hooks deste bloco, que precisa valer inteiro.
    pub async fn fire(&self, hooks: &Value, firing: &Firing) -> Outcome {
        self.fire_in(&self.session(), hooks, firing).await
    }

    /// O [`Bench::fire`] numa sessão dada.
    pub async fn fire_in(&self, session: &Session, hooks: &Value, firing: &Firing) -> Outcome {
        let hooks = hooks_of(hooks);
        self.engine
            .fire(&hooks, session, firing, &CancellationToken::new())
            .await
    }
}

/// Os hooks de um bloco que precisa valer inteiro.
pub fn hooks_of(hooks: &Value) -> Vec<Hook> {
    let parsed = parse(hooks);
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
    parsed.hooks
}

/// Um bloco com um grupo só, de um evento, com estes handlers.
pub fn block(event: HookEvent, matcher: Option<&str>, handlers: &[Value]) -> Value {
    let mut group = Map::new();
    if let Some(matcher) = matcher {
        group.insert("matcher".to_owned(), matcher.into());
    }
    group.insert("hooks".to_owned(), Value::Array(handlers.to_vec()));
    json!({ event.as_str(): [group] })
}

/// Um handler `command` que roda o script.
pub fn command(script: &str) -> Value {
    json!({ "type": "command", "command": script })
}

/// Um handler `command` com campos a mais.
pub fn command_with(script: &str, extra: &Value) -> Value {
    let mut handler = command(script);
    handler
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    handler
}

/// O disparo de um evento sem campos próprios.
pub fn firing(event: HookEvent, subject: Option<&str>) -> Firing {
    Firing {
        event,
        subject: subject.map(str::to_owned),
        aliases: Vec::new(),
        fields: Map::new(),
    }
}

/// O disparo de um evento de tool, com o nome e o input como o hook os vê.
pub fn tool(event: HookEvent, name: &str, input: &Value) -> Firing {
    let mut fields = Map::new();
    fields.insert("tool_name".to_owned(), name.into());
    fields.insert("tool_input".to_owned(), input.clone());
    Firing {
        event,
        subject: Some(name.to_owned()),
        aliases: Vec::new(),
        fields,
    }
}

/// Os avisos do resultado, só com o tipo e o texto.
pub fn notices(outcome: &Outcome) -> Vec<(HookNoticeKind, String)> {
    outcome
        .notices
        .iter()
        .map(|notice| (notice.kind, notice.text.clone()))
        .collect()
}

/// Quanto um teste espera uma condição antes de desistir. O limite só declara a falha: com a
/// máquina carregada, um hook em segundo plano leva mais que alguns segundos para terminar.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// Espera, até a [`PATIENCE`], que a condição valha.
pub async fn eventually(mut condition: impl FnMut() -> bool) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < PATIENCE {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    condition()
}

/// Espera `future` até a [`PATIENCE`].
pub async fn within<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(PATIENCE, future)
        .await
        .expect("o motor não terminou a tempo")
}

/// Se o processo ainda existe.
pub fn alive(pid: i32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|status| status.success())
}

/// O aviso de um hook, para comparar.
pub fn notice(event: HookEvent, hook: &str, kind: HookNoticeKind, text: &str) -> HookNotice {
    HookNotice {
        event,
        subject: None,
        hook: hook.to_owned(),
        kind,
        text: text.to_owned(),
    }
}

/// Um arquivo da bancada lido como texto.
pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}
