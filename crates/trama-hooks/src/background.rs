//! Os hooks em segundo plano (`async` e `asyncRewake`, §5.5 de
//! `docs/research/m4b-claude-code-hooks.md`).
//!
//! O evento não espera por eles, e o que eles respondem não decide nada. Quando um termina, o
//! `additionalContext` e o `systemMessage` dele ficam guardados para o modelo, na sessão, até
//! quem roda o turno os buscar com [`crate::Engine::take_later`]. O `async` roda sem prazo; o
//! `asyncRewake` tem o prazo do hook, e o exit 2 dele guarda o stderr, ou o stdout sem stderr,
//! pedindo para acordar o modelo. Os que ainda rodam morrem com o motor.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use trama_core::redaction::Unnamed;
use trama_core::{HookEvent, HookNotice, HookNoticeKind};

use crate::hook::Command;
use crate::limit;
use crate::outcome::{Reply, Stdout, text};
use crate::process::{self, Groups, Launch};

/// O que os hooks em segundo plano de uma sessão deixaram ao terminar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Later {
    /// Os textos para o modelo, com o evento do hook que mandou cada um, na ordem em que os hooks
    /// terminaram.
    pub context: Vec<(HookEvent, String)>,
    /// Um aviso por texto guardado e por falha.
    pub notices: Vec<HookNotice>,
    /// Se um `asyncRewake` saiu com 2 e pede para acordar o modelo.
    pub rewake: bool,
}

impl Later {
    /// Se nenhum hook deixou nada.
    pub const fn is_empty(&self) -> bool {
        self.context.is_empty() && self.notices.is_empty()
    }

    fn absorb(&mut self, other: Self) {
        self.context.extend(other.context);
        self.notices.extend(other.notices);
        self.rewake |= other.rewake;
    }
}

/// Os hooks em segundo plano de um motor e o que eles deixaram. Quando o motor sai, os que ainda
/// rodam morrem.
#[derive(Debug, Default)]
pub struct Background {
    stop: CancellationToken,
    shared: Arc<Shared>,
}

#[derive(Debug, Default)]
struct Shared {
    later: Mutex<HashMap<String, Later>>,
    groups: Groups,
}

impl Drop for Background {
    fn drop(&mut self) {
        self.stop.cancel();
        self.shared.groups.kill_all();
    }
}

/// Um hook em segundo plano pronto para rodar.
#[derive(Debug)]
pub struct Job {
    pub command: Command,
    pub environment: Vec<(OsString, OsString)>,
    pub dir: PathBuf,
    pub input: Vec<u8>,
    pub limit: Option<Duration>,
    /// Se o exit 2 acorda o modelo.
    pub rewake: bool,
    pub session: String,
    pub event: HookEvent,
    pub subject: Option<String>,
    pub label: String,
    pub secrets: Unnamed,
    pub outputs: Option<PathBuf>,
}

impl Background {
    /// Começa o hook sem esperar por ele.
    pub fn spawn(&self, job: Job) {
        let shared = Arc::clone(&self.shared);
        let stop = self.stop.clone();
        tokio::spawn(async move {
            let launch = Launch {
                environment: &job.environment,
                dir: &job.dir,
                groups: Some(&shared.groups),
            };
            let ended =
                process::run(&job.command, launch, job.input.clone(), job.limit, &stop).await;
            let later = job.later(Reply::of(ended));
            if !later.is_empty() {
                shared
                    .later
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(job.session)
                    .or_default()
                    .absorb(later);
            }
        });
    }

    /// Se um `asyncRewake` da sessão saiu com 2 desde a última vez que alguém tirou o que eles
    /// deixaram, sem tirar nada.
    pub fn wakes(&self, session: &str) -> bool {
        self.shared
            .later
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .is_some_and(|later| later.rewake)
    }

    /// Tira o que os hooks da sessão deixaram desde a última vez.
    pub fn take(&self, session: &str) -> Later {
        self.shared
            .later
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session)
            .unwrap_or_default()
    }
}

impl Job {
    /// O que a resposta do hook deixa para o modelo.
    fn later(&self, reply: Reply) -> Later {
        let mut later = Later::default();
        match reply {
            Reply::Exited {
                code: 2,
                stdout,
                stderr,
            } if self.rewake => {
                let text = if stderr.is_empty() {
                    stdout.trim()
                } else {
                    &stderr
                };
                if !text.is_empty() {
                    self.context(&mut later, text);
                    later.rewake = true;
                }
            }
            Reply::Exited {
                code,
                stdout,
                stderr,
            } => match response(&stdout) {
                Some(json) => self.response(&mut later, &json),
                None if code != 0 => {
                    let reason = match stderr.as_str() {
                        "" => format!("saiu com o código {code}"),
                        stderr => format!("saiu com o código {code}: {stderr}"),
                    };
                    self.notice(&mut later, HookNoticeKind::Failed, &reason);
                }
                None => {}
            },
            Reply::Failed(reason) | Reply::TimedOut(reason) => {
                self.notice(&mut later, HookNoticeKind::Failed, &reason);
            }
            Reply::Interrupted | Reply::Skipped(_) => {}
        }
        later
    }

    /// O `additionalContext` e o `systemMessage` da resposta, os dois para o modelo.
    fn response(&self, later: &mut Later, json: &Map<String, Value>) {
        let specific = json
            .get("hookSpecificOutput")
            .and_then(Value::as_object)
            .filter(|specific| {
                text(Some(specific), "hookEventName").is_none_or(|name| name == self.event.as_str())
            });
        let texts = [
            text(specific, "additionalContext"),
            text(Some(json), "systemMessage"),
        ];
        for found in texts
            .into_iter()
            .flatten()
            .filter(|found| !found.is_empty())
        {
            self.context(later, found);
        }
    }

    fn context(&self, later: &mut Later, text: &str) {
        let text = limit::limited(&self.redacted(text), self.event, self.outputs.as_deref());
        self.notice(later, HookNoticeKind::Context, &text);
        later.context.push((self.event, text));
    }

    fn notice(&self, later: &mut Later, kind: HookNoticeKind, text: &str) {
        later.notices.push(HookNotice {
            event: self.event,
            subject: self.subject.clone(),
            hook: self.redacted(&self.label),
            kind,
            text: self.redacted(text),
        });
    }

    fn redacted(&self, text: &str) -> String {
        self.secrets.text(text).into_owned()
    }
}

/// O JSON da resposta de um hook em segundo plano: o stdout inteiro, ou uma linha só com ele,
/// para o hook poder escrever outras coisas antes.
fn response(stdout: &str) -> Option<Map<String, Value>> {
    if let Stdout::Json(json) = Stdout::read(stdout) {
        return Some(json);
    }
    stdout.lines().find_map(|line| match Stdout::read(line) {
        Stdout::Json(json) => Some(json),
        Stdout::Invalid(_) | Stdout::Plain(_) => None,
    })
}
