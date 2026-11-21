//! O disparo de um evento (I09, I17 do grill do M4b).
//!
//! Os hooks do evento cujo matcher casa rodam todos ao mesmo tempo, cada um com a entrada JSON no
//! stdin, e as respostas viram um [`Outcome`] só, com a decisão mais forte, os contextos e os
//! avisos.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use futures_util::future::join_all;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use trama_core::HookEvent;

use crate::hook::{Handler, Hook};
use crate::outcome::{Outcome, Reply};
use crate::process::{self, Launch};

/// O que substitui um segredo nos textos que um hook devolve.
pub const REDACTED: &str = "[redacted]";

/// O menor segredo que a redação procura: um texto mais curto apareceria em qualquer lugar.
const SHORTEST_SECRET: usize = 8;

/// O motor de hooks de um processo: o ambiente com que cada hook começa e os segredos que somem
/// dos textos dos hooks.
#[derive(Clone, Default)]
pub struct Engine {
    environment: Vec<(OsString, OsString)>,
    secrets: Vec<String>,
}

// O ambiente e os segredos ficam de fora: o `Debug` do runtime aparece em logs e erros.
impl fmt::Debug for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Engine")
            .field("variables", &self.environment.len())
            .field("secrets", &self.secrets.len())
            .finish()
    }
}

/// A sessão em que um evento dispara: a thread e o checkout dela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// O `session_id` dos hooks: o id da thread (I08).
    pub id: String,
    /// A raiz do checkout: o cwd do hook e o `CLAUDE_PROJECT_DIR`.
    pub root: PathBuf,
}

/// Um disparo de um evento: o evento, o valor que o matcher dele vê e os campos próprios dele na
/// entrada do hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firing {
    pub event: HookEvent,
    /// O valor do matcher, como o nome da tool no `PreToolUse`; `None` num evento sem matcher,
    /// em que todo grupo casa.
    pub subject: Option<String>,
    /// Os campos da entrada além dos comuns, como `tool_name` e `tool_input`.
    pub fields: Map<String, Value>,
}

impl Engine {
    /// O motor cujos hooks começam com estas variáveis, e só com elas, mais as da sessão. Quem
    /// chama tira delas o que um hook não pode ver, como as credenciais dos providers.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
            secrets: Vec::new(),
        }
    }

    /// O motor que troca estes segredos por [`REDACTED`] em tudo o que um hook devolve como texto:
    /// os motivos, os contextos, as mensagens e as falhas.
    #[must_use]
    pub fn redacting(mut self, secrets: impl IntoIterator<Item = String>) -> Self {
        self.secrets.extend(
            secrets
                .into_iter()
                .filter(|secret| secret.chars().count() >= SHORTEST_SECRET),
        );
        self
    }

    /// Roda os hooks do evento cujo matcher casa, todos ao mesmo tempo e até o fim, e junta as
    /// respostas. Entre os que casam, os de mesma chave ([`crate::Identity`]) rodam uma vez, com
    /// o primeiro deles. O cancelamento mata os que ainda rodam.
    pub async fn fire<'a>(
        &self,
        hooks: impl IntoIterator<Item = &'a Hook>,
        session: &Session,
        firing: &Firing,
        cancel: &CancellationToken,
    ) -> Outcome {
        let mut seen = HashSet::new();
        let matched: Vec<&Hook> = hooks
            .into_iter()
            .filter(|hook| hook.event == firing.event)
            .filter(|hook| {
                firing
                    .subject
                    .as_deref()
                    .is_none_or(|subject| hook.matcher.matches(subject))
            })
            .filter(|hook| seen.insert(&hook.identity))
            .collect();
        if matched.is_empty() {
            return Outcome::default();
        }
        let input = input(session, firing);
        let environment = self.environment_of(session);
        let launch = Launch {
            environment: &environment,
            dir: &session.root,
        };
        let input = &input;
        let replies = join_all(matched.iter().map(|&hook| async move {
            let reply = match &hook.handler {
                Handler::Command(command) => {
                    Reply::of(process::run(command, launch, input.clone(), cancel).await)
                }
                Handler::NotRun(_) => Reply::Silent,
            };
            (hook, reply)
        }))
        .await;
        let mut outcome = Outcome::default();
        for (hook, reply) in replies {
            outcome.absorb(firing, &hook.handler.label(), reply, &|text| {
                self.redacted(text)
            });
        }
        outcome
    }

    /// O ambiente de um hook da sessão: o do motor com o `CLAUDE_PROJECT_DIR` e o
    /// `TRAMA_PROJECT_DIR` na raiz do checkout.
    fn environment_of(&self, session: &Session) -> Vec<(OsString, OsString)> {
        const PROJECT: [&str; 2] = ["CLAUDE_PROJECT_DIR", "TRAMA_PROJECT_DIR"];
        let mut environment: Vec<(OsString, OsString)> = self
            .environment
            .iter()
            .filter(|(name, _)| !PROJECT.iter().any(|project| name == project))
            .cloned()
            .collect();
        for name in PROJECT {
            environment.push((name.into(), session.root.clone().into_os_string()));
        }
        environment
    }

    fn redacted(&self, text: &str) -> String {
        self.secrets.iter().fold(text.to_owned(), |text, secret| {
            text.replace(secret, REDACTED)
        })
    }
}

/// A entrada JSON do hook: os campos comuns e os do evento.
fn input(session: &Session, firing: &Firing) -> Vec<u8> {
    let mut input = Map::new();
    input.insert("session_id".to_owned(), session.id.clone().into());
    input.insert("cwd".to_owned(), session.root.display().to_string().into());
    input.insert("hook_event_name".to_owned(), firing.event.as_str().into());
    input.extend(firing.fields.clone());
    serde_json::to_vec(&Value::Object(input)).unwrap_or_default()
}
