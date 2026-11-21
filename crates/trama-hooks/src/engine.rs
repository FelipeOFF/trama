//! O disparo de um evento (I09, I17 do grill do M4b).
//!
//! Os hooks do evento cujo matcher casa, e cujo `if` casa a chamada nos eventos de tool, rodam
//! todos ao mesmo tempo, cada um com a entrada JSON no stdin, e as respostas viram um [`Outcome`]
//! só, com a decisão mais forte, os contextos e os avisos. Os hooks em segundo plano começam sem o
//! disparo esperar por eles, e o que deixam fica para [`Engine::take_later`].

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Map, Value};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use trama_core::{HookEvent, HookNotice, HookNoticeKind};

use crate::background::{Background, Job, Later};
use crate::contract;
use crate::hook::{Handler, Hook, Run, SESSION_END_BUDGET, SESSION_END_MAX};
use crate::http::{self, Call};
use crate::mcp::{self, McpSource};
use crate::outcome::{Heard, Outcome, Reply};
use crate::policy::HttpPolicy;
use crate::process::{self, Launch};
use crate::prompt::{self, PROMPT_LIMIT, PromptSource};
use crate::rule::Place;

/// Um hook do disparo com a posição dele entre os hooks dados.
type Placed<'a> = (usize, &'a Hook);

/// O que os hooks que um disparo espera dividem: a sessão, o disparo, a entrada, o ambiente, as
/// vagas dos hooks `prompt`, o orçamento do `SessionEnd` e o cancelamento.
#[derive(Clone, Copy)]
struct Shared<'a> {
    session: &'a Session,
    firing: &'a Firing,
    entry: &'a Value,
    /// A entrada em JSON.
    input: &'a [u8],
    environment: &'a [(OsString, OsString)],
    slots: &'a Semaphore,
    budget: Option<Duration>,
    cancel: &'a CancellationToken,
}

/// O que substitui um segredo nos textos que um hook devolve.
pub const REDACTED: &str = "[redacted]";

/// O menor segredo que a redação procura: um texto mais curto apareceria em qualquer lugar.
const SHORTEST_SECRET: usize = 8;

/// O motor de hooks de um processo: o ambiente com que cada hook começa, os segredos que somem
/// dos textos dos hooks e os hooks em segundo plano, que morrem com o motor.
#[derive(Clone, Default)]
pub struct Engine {
    environment: Vec<(OsString, OsString)>,
    secrets: Vec<String>,
    background: Arc<Background>,
    http: Arc<http::Lazy>,
}

// O ambiente e os segredos ficam de fora: o `Debug` do runtime aparece em logs e erros.
impl fmt::Debug for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Engine")
            .field("variables", &self.environment.len())
            .field("secrets", &self.secrets.len())
            .finish_non_exhaustive()
    }
}

/// Um disparo e os hooks dele que rodaram bem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracked {
    /// O que os hooks do disparo decidiram juntos.
    pub outcome: Outcome,
    /// As posições, entre os hooks dados ao disparo, dos que o disparo esperou e que rodaram bem:
    /// saíram com um código que não é o 2 e sem falha. Como no Claude Code, uma falha, o exit 2 e
    /// o fim do prazo não contam, nem um hook que não roda ou que roda em segundo plano.
    pub succeeded: Vec<usize>,
}

/// Quem vê o `statusMessage` de cada hook quando ele começa a rodar.
pub type StatusSink = Arc<dyn Fn(HookNotice) + Send + Sync>;

/// O valor de uma variável dos headers de um hook `http` que o ambiente não tem, ou `None`.
pub type SecretValue = Pin<Box<dyn Future<Output = Option<String>> + Send>>;

/// Quem dá, depois do ambiente, o valor de uma variável dos headers de um hook `http`: o cofre de
/// segredos (I51, I56).
pub type SecretSource = Arc<dyn Fn(SecretRequest) -> SecretValue + Send + Sync>;

/// Uma variável que os headers de um hook `http` pedem e que o ambiente não tem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRequest {
    /// O nome da variável.
    pub name: String,
    /// Se o hook vem de uma fonte que chega com o checkout ([`Hook::from_checkout`]).
    pub from_checkout: bool,
    /// O hook, como nos avisos: a URL.
    pub hook: String,
}

/// A sessão em que um evento dispara: a thread, o checkout dela, o transcript, a pasta dos textos
/// grandes demais e quem vê os hooks rodando.
#[derive(Clone)]
pub struct Session {
    /// O `session_id` dos hooks: o id da thread (I08).
    pub id: String,
    /// A raiz do checkout: o cwd do hook e o `CLAUDE_PROJECT_DIR`.
    pub root: PathBuf,
    /// O JSONL da conversa, o `transcript_path` dos hooks (I20); sem ele, a entrada não tem o
    /// campo.
    pub transcript: Option<PathBuf>,
    /// A pasta da sessão, onde fica cada texto de hook acima do limite; sem ela, o texto é
    /// cortado.
    pub outputs: Option<PathBuf>,
    /// Quem vê o `statusMessage` enquanto o hook roda.
    pub status: Option<StatusSink>,
    /// O que as settings deixam os hooks `http` fazer.
    pub http: HttpPolicy,
    /// De onde vêm as variáveis dos headers que o ambiente não tem; sem ele, só do ambiente.
    pub secrets: Option<SecretSource>,
    /// Quem chama as tools dos hooks `mcp_tool`; sem ele, um hook `mcp_tool` falha.
    pub mcp: Option<McpSource>,
    /// Quem responde aos hooks `prompt`; sem ele, um hook `prompt` falha.
    pub model: Option<PromptSource>,
}

impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Session")
            .field("id", &self.id)
            .field("root", &self.root)
            .field("transcript", &self.transcript)
            .field("outputs", &self.outputs)
            .field("status", &self.status.is_some())
            .field("http", &self.http)
            .field("secrets", &self.secrets.is_some())
            .field("mcp", &self.mcp.is_some())
            .field("model", &self.model.is_some())
            .finish()
    }
}

impl Session {
    /// A sessão da thread `id`, com o checkout em `root`, sem transcript, sem pasta para os textos
    /// grandes demais, sem ninguém vendo os hooks rodarem, sem limite nos hooks `http`, com as
    /// variáveis dos headers só do ambiente, sem MCP e sem modelo.
    pub fn new(id: impl Into<String>, root: impl Into<PathBuf>) -> Self {
        Self {
            id: id.into(),
            root: root.into(),
            transcript: None,
            outputs: None,
            status: None,
            http: HttpPolicy::default(),
            secrets: None,
            mcp: None,
            model: None,
        }
    }
}

/// Um disparo de um evento: o evento, o valor que o matcher dele vê e os campos próprios dele na
/// entrada do hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firing {
    pub event: HookEvent,
    /// O valor do matcher, como o nome da tool no `PreToolUse`; `None` num evento sem matcher,
    /// ou quando o valor não é conhecido, em que todo grupo casa.
    pub subject: Option<String>,
    /// Os outros valores que o matcher e o `if` casam no lugar do `subject`, como o nome de uma
    /// tool MCP pelos outros nomes do servidor deduplicado (I47). A entrada do hook leva só o
    /// `subject`.
    pub aliases: Vec<String>,
    /// Os campos da entrada além dos comuns, como `tool_name` e `tool_input`.
    pub fields: Map<String, Value>,
}

impl Engine {
    /// O motor cujos hooks começam com estas variáveis, e só com elas, mais as da sessão. Quem
    /// chama tira delas o que um hook não pode ver, como as credenciais dos providers.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
            ..Self::default()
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

    /// Roda os hooks do evento que casam, todos ao mesmo tempo e até o fim, e junta as respostas.
    /// Entre os que casam, os de mesma chave ([`crate::Identity`]) rodam uma vez, com o primeiro
    /// deles. Os hooks em segundo plano só começam. O cancelamento mata os que o disparo espera.
    pub async fn fire<'a>(
        &self,
        hooks: impl IntoIterator<Item = &'a Hook>,
        session: &Session,
        firing: &Firing,
        cancel: &CancellationToken,
    ) -> Outcome {
        self.fire_tracked(hooks, session, firing, cancel)
            .await
            .outcome
    }

    /// O [`Engine::fire`] que diz também quais hooks rodaram bem, o que tira um hook `once`.
    pub async fn fire_tracked<'a>(
        &self,
        hooks: impl IntoIterator<Item = &'a Hook>,
        session: &Session,
        firing: &Firing,
        cancel: &CancellationToken,
    ) -> Tracked {
        let home = self.variable("HOME").map(PathBuf::from);
        let place = Place {
            root: &session.root,
            home: home.as_deref(),
        };
        let mut seen = HashSet::new();
        let matched: Vec<Placed<'_>> = hooks
            .into_iter()
            .enumerate()
            .filter(|(_, hook)| hook.event == firing.event)
            .filter(|(_, hook)| {
                firing.subject.as_deref().is_none_or(|subject| {
                    std::iter::once(subject)
                        .chain(firing.aliases.iter().map(String::as_str))
                        .any(|value| hook.matcher.matches(value))
                })
            })
            .filter(|(_, hook)| holds(hook, firing, place))
            .filter(|(_, hook)| seen.insert(&hook.identity))
            .collect();
        if matched.is_empty() {
            return Tracked::default();
        }
        let entry = input(session, firing);
        let input = serde_json::to_vec(&entry).unwrap_or_default();
        let environment = self.environment_of(session);
        let (waited, background): (Vec<Placed<'_>>, Vec<Placed<'_>>) = matched
            .into_iter()
            .partition(|(_, hook)| !hook.in_background());
        for (_, hook) in background {
            self.start_background(hook, session, firing, &environment, &input);
        }
        let shared = Shared {
            session,
            firing,
            entry: &entry,
            input: &input,
            environment: &environment,
            slots: &Semaphore::new(PROMPT_LIMIT),
            budget: (firing.event == HookEvent::SessionEnd)
                .then(|| session_end_budget(waited.iter().map(|&(_, hook)| hook))),
            cancel,
        };
        let shared = &shared;
        let replies = join_all(waited.iter().map(|&(position, hook)| async move {
            (position, hook, self.answer(hook, shared).await)
        }))
        .await;
        let redact = |text: &str| redact(&self.secrets, text);
        let mut outcome = Outcome::default();
        let mut succeeded = Vec::new();
        for (position, hook, reply) in replies {
            let heard = Heard {
                firing,
                hook,
                redact: &redact,
                outputs: session.outputs.as_deref(),
            };
            if outcome.absorb(reply, heard) {
                succeeded.push(position);
            }
        }
        outcome.settle(firing.event);
        Tracked { outcome, succeeded }
    }

    /// Roda um hook que o disparo espera e devolve o que ele respondeu.
    async fn answer(&self, hook: &Hook, shared: &Shared<'_>) -> Reply {
        let Shared {
            session,
            firing,
            cancel,
            ..
        } = *shared;
        let limit = shared.budget.or_else(|| hook.timeout());
        let started = || status(session, firing, hook, &self.secrets);
        match &hook.handler {
            Handler::Command(command) => {
                started();
                let environment = of_hook(shared.environment, hook);
                let launch = Launch {
                    environment: &environment,
                    dir: &session.root,
                    groups: None,
                };
                Reply::of(process::run(command, launch, shared.input.to_vec(), limit, cancel).await)
            }
            Handler::Http(request) => {
                started();
                let environment = of_hook(shared.environment, hook);
                let call = Call {
                    input: shared.input,
                    environment: &environment,
                    policy: &session.http,
                    secrets: session.secrets.as_ref(),
                    from_checkout: hook.from_checkout,
                };
                http::run(&self.http, request, call, limit, cancel).await
            }
            Handler::McpTool(call) => {
                started();
                mcp::run(call, session.mcp.as_ref(), shared.entry, limit, cancel).await
            }
            Handler::Prompt(_) if !contract::runs_prompt(firing.event) => Reply::Skipped(format!(
                "o Claude Code não roda hooks `prompt` no {}",
                firing.event
            )),
            Handler::Prompt(asked) => {
                let call = prompt::Call {
                    source: session.model.as_ref(),
                    event: firing.event,
                    input: shared.input,
                    slots: shared.slots,
                    limit,
                    cancel,
                };
                prompt::run(asked, call, started).await
            }
            Handler::NotRun(kind) => Reply::Skipped(format!(
                "o Trama aceita hooks do tipo `{kind}` e ainda não os roda"
            )),
        }
    }

    /// Tira o que os hooks em segundo plano da sessão deixaram ao terminar, desde a última vez.
    pub fn take_later(&self, session: &str) -> Later {
        self.background.take(session)
    }

    /// Se um `asyncRewake` da sessão saiu com 2 e pede para acordar o modelo, sem tirar o que os
    /// hooks em segundo plano deixaram.
    pub fn wakes(&self, session: &str) -> bool {
        self.background.wakes(session)
    }

    fn start_background(
        &self,
        hook: &Hook,
        session: &Session,
        firing: &Firing,
        environment: &[(OsString, OsString)],
        input: &[u8],
    ) {
        let Handler::Command(command) = &hook.handler else {
            return;
        };
        self.background.spawn(Job {
            command: command.clone(),
            environment: of_hook(environment, hook).into_owned(),
            dir: session.root.clone(),
            input: input.to_vec(),
            limit: hook.timeout(),
            rewake: command.run == Run::Rewake,
            session: session.id.clone(),
            event: firing.event,
            subject: firing.subject.clone(),
            label: hook.handler.label(),
            secrets: self.secrets.clone(),
            outputs: session.outputs.clone(),
        });
    }

    fn variable(&self, name: &str) -> Option<&OsString> {
        self.environment
            .iter()
            .rev()
            .find(|(variable, _)| variable == name)
            .map(|(_, value)| value)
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
}

/// O ambiente de um hook: o da sessão com as variáveis do próprio hook por cima.
fn of_hook<'a>(
    environment: &'a [(OsString, OsString)],
    hook: &Hook,
) -> Cow<'a, [(OsString, OsString)]> {
    if hook.environment.is_empty() {
        return Cow::Borrowed(environment);
    }
    let own = |name: &OsString| {
        hook.environment
            .iter()
            .any(|(variable, _)| variable == name)
    };
    Cow::Owned(
        environment
            .iter()
            .filter(|(name, _)| !own(name))
            .chain(&hook.environment)
            .cloned()
            .collect(),
    )
}

/// O texto com cada segredo trocado por [`REDACTED`].
pub fn redact(secrets: &[String], text: &str) -> String {
    secrets.iter().fold(text.to_owned(), |text, secret| {
        text.replace(secret, REDACTED)
    })
}

/// Se o `if` do hook deixa ele rodar: sem `if`, sempre; com `if`, só nos eventos de tool e quando
/// a chamada casa a regra.
fn holds(hook: &Hook, firing: &Firing, place: Place<'_>) -> bool {
    let Some(rule) = &hook.condition else {
        return true;
    };
    if !contract::checks_condition(firing.event) {
        return false;
    }
    let tool = firing
        .fields
        .get("tool_name")
        .and_then(Value::as_str)
        .or(firing.subject.as_deref())
        .unwrap_or_default();
    let input = firing.fields.get("tool_input").unwrap_or(&Value::Null);
    std::iter::once(tool)
        .chain(firing.aliases.iter().map(String::as_str))
        .any(|tool| rule.matches(tool, input, place))
}

/// O orçamento dos hooks de um `SessionEnd`, todos juntos: 1,5 s, ou o maior `timeout` declarado,
/// até 60 s.
fn session_end_budget<'a>(hooks: impl Iterator<Item = &'a Hook>) -> Duration {
    hooks
        .filter_map(|hook| hook.timeout)
        .fold(SESSION_END_BUDGET, Duration::max)
        .min(SESSION_END_MAX)
}

/// Avisa quem acompanha a sessão que o hook começou, com o `statusMessage` dele.
fn status(session: &Session, firing: &Firing, hook: &Hook, secrets: &[String]) {
    if let (Some(sink), Some(message)) = (&session.status, &hook.status_message) {
        sink(HookNotice {
            event: firing.event,
            subject: firing.subject.clone(),
            hook: redact(secrets, &hook.handler.label()),
            kind: HookNoticeKind::Running,
            text: redact(secrets, message),
        });
    }
}

/// A entrada JSON do hook: os campos comuns e os do evento.
fn input(session: &Session, firing: &Firing) -> Value {
    let mut input = Map::new();
    input.insert("session_id".to_owned(), session.id.clone().into());
    if let Some(transcript) = &session.transcript {
        input.insert(
            "transcript_path".to_owned(),
            transcript.display().to_string().into(),
        );
    }
    input.insert("cwd".to_owned(), session.root.display().to_string().into());
    input.insert("hook_event_name".to_owned(), firing.event.as_str().into());
    input.extend(firing.fields.clone());
    Value::Object(input)
}
