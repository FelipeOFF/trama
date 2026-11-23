//! Os servidores MCP de uma thread (I34): cada um conecta numa task própria assim que é
//! declarado, sem segurar quem o declarou, e quem precisa das tools espera os que ainda conectam.
//! A primeira conexão já tem o prazo de conexão dos [`Timeouts`]; a espera por um servidor que
//! reconecta para nesse mesmo prazo, e ele segue conectando (J33).
//!
//! Um servidor que caiu depois de conectar reconecta sozinho, com espera crescente a partir de
//! 1 s, até o número de reconexões dos [`Timeouts`]. Um que nem conectou fica indisponível, com o
//! motivo, até a declaração dele mudar. Largar os servidores derruba as conexões e mata os
//! processos.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::config::{Launch, ServerConfig, Timeouts};
use crate::connection::Connection;
use crate::elicitation::{Answerers, Answering, Elicitor};

/// A primeira espera antes de reconectar; cada tentativa seguinte espera o dobro.
const FIRST_BACKOFF: Duration = Duration::from_secs(1);

/// O estado de um servidor.
#[derive(Debug, Clone)]
pub enum State {
    /// Conectando, pela primeira vez ou depois de cair.
    Connecting,
    Ready(Arc<Connection>),
    /// Indisponível, com o motivo.
    Failed(String),
}

/// Os servidores declarados de uma thread, pelo nome.
#[derive(Debug)]
pub struct Servers {
    launch: Launch,
    timeouts: Mutex<Timeouts>,
    entries: Mutex<BTreeMap<String, Arc<Server>>>,
    /// Quem responde às perguntas dos servidores.
    answerers: Answerers,
}

/// Um servidor declarado e a sua conexão.
#[derive(Debug)]
pub struct Server {
    pub config: ServerConfig,
    answerers: Answerers,
    state: watch::Sender<State>,
    /// Se o servidor já conectou alguma vez: daí em diante, conectar é reconectar.
    connected_once: AtomicBool,
    task: Mutex<Option<AbortHandle>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let task = lock(&self.task).take();
        if let Some(task) = task {
            task.abort();
        }
    }
}

impl Servers {
    /// Nenhum servidor ainda, com os processos stdio subindo de `launch`.
    pub fn new(launch: Launch) -> Self {
        Self {
            launch,
            timeouts: Mutex::new(Timeouts::default()),
            entries: Mutex::new(BTreeMap::new()),
            answerers: Answerers::default(),
        }
    }

    /// Passa a responder às perguntas dos servidores com `elicitor` enquanto o guarda viver.
    /// Sem ninguém para responder, a pergunta é recusada.
    pub fn answer_with(&self, elicitor: Arc<dyn Elicitor>) -> Answering {
        self.answerers.answer_with(elicitor)
    }

    /// Passa a valer a lista `servers`: os novos e os de declaração mudada conectam, numa task
    /// cada um, e os que saíram da lista são derrubados. Os de declaração igual continuam como
    /// estão. Precisa rodar dentro de um runtime tokio.
    pub fn reconcile(&self, servers: Vec<ServerConfig>, timeouts: Timeouts) {
        *lock(&self.timeouts) = timeouts;
        let mut entries = lock(&self.entries);
        let mut kept = BTreeMap::new();
        for config in servers {
            let entry = match entries.remove(&config.name) {
                Some(entry) if entry.config == config => entry,
                _ => {
                    let entry = Arc::new(Server::new(config, self.answerers.clone()));
                    entry.connect(self.launch.clone(), timeouts, 0);
                    entry
                }
            };
            kept.insert(entry.config.name.clone(), entry);
        }
        *entries = kept;
    }

    /// Se não há nenhum servidor declarado.
    pub fn is_empty(&self) -> bool {
        lock(&self.entries).is_empty()
    }

    /// Os nomes dos servidores declarados, em ordem de nome, sem olhar o estado deles.
    pub fn names(&self) -> Vec<String> {
        lock(&self.entries).keys().cloned().collect()
    }

    /// Os tempos que valem agora.
    pub fn timeouts(&self) -> Timeouts {
        *lock(&self.timeouts)
    }

    /// Cada servidor com o estado dele agora, sem esperar, em ordem de nome.
    pub fn snapshot(&self) -> Vec<(String, State)> {
        self.servers()
            .into_iter()
            .map(|server| {
                let state = server.state.borrow().clone();
                (server.config.name.clone(), state)
            })
            .collect()
    }

    /// Cada servidor com o estado dele depois de terminar de conectar, em ordem de nome. Um que
    /// caiu começa a reconectar. A espera pelos que reconectam, todos juntos, vai até o prazo de
    /// conexão; o que ainda reconecta quando ela acaba volta [`State::Connecting`].
    pub async fn settled(&self) -> Vec<(String, State)> {
        let timeouts = self.timeouts();
        let deadline = deadline(timeouts);
        let servers = self.servers();
        let mut settled = Vec::with_capacity(servers.len());
        for server in servers {
            let state = server.settled(&self.launch, timeouts, deadline).await;
            settled.push((server.config.name.clone(), state));
        }
        settled
    }

    /// O estado do servidor depois de terminar de conectar, como em [`Servers::settled`].
    pub async fn settle(&self, server: &Arc<Server>) -> State {
        let timeouts = self.timeouts();
        server
            .settled(&self.launch, timeouts, deadline(timeouts))
            .await
    }

    /// A conexão do servidor caiu: ela passa a reconectar.
    pub fn notice_loss(&self, server: &Arc<Server>) {
        server.notice_loss(&self.launch, self.timeouts());
    }

    /// O servidor com este nome, se está declarado.
    pub fn server(&self, name: &str) -> Option<Arc<Server>> {
        lock(&self.entries).get(name).cloned()
    }

    fn servers(&self) -> Vec<Arc<Server>> {
        lock(&self.entries).values().cloned().collect()
    }
}

impl Server {
    fn new(config: ServerConfig, answerers: Answerers) -> Self {
        Self {
            config,
            answerers,
            state: watch::Sender::new(State::Connecting),
            connected_once: AtomicBool::new(false),
            task: Mutex::new(None),
        }
    }

    /// O estado depois de terminar de conectar, ou [`State::Connecting`] se ele ainda reconecta no
    /// `deadline`. Uma conexão que caiu começa a reconectar. A primeira conexão não olha o
    /// `deadline`: ela tem o próprio prazo, e os dois disputariam o motivo da falha.
    async fn settled(
        self: &Arc<Self>,
        launch: &Launch,
        timeouts: Timeouts,
        deadline: Option<Instant>,
    ) -> State {
        self.notice_loss(launch, timeouts);
        let mut receiver = self.state.subscribe();
        let wait = async {
            receiver
                .wait_for(|state| !matches!(state, State::Connecting))
                .await
                .map(|state| state.clone())
        };
        let state = match deadline.filter(|_| self.connected_once.load(Ordering::SeqCst)) {
            Some(deadline) => match tokio::time::timeout_at(deadline, wait).await {
                Ok(state) => state,
                Err(_) => return State::Connecting,
            },
            None => wait.await,
        };
        state.unwrap_or_else(|_| State::Failed("the server was removed".to_owned()))
    }

    /// Se a conexão do servidor caiu, ela passa a reconectar.
    fn notice_loss(self: &Arc<Self>, launch: &Launch, timeouts: Timeouts) {
        let reconnects = timeouts.max_reconnects > 0;
        let lost = self.state.send_if_modified(|state| {
            let closed = matches!(state, State::Ready(connection) if connection.is_closed());
            if closed {
                *state = if reconnects {
                    State::Connecting
                } else {
                    State::Failed("its connection was lost".to_owned())
                };
            }
            closed
        });
        if lost && reconnects {
            tracing::warn!(server = %self.config.name, "MCP server connection lost; reconnecting");
            self.connect(launch.clone(), timeouts, 1);
        }
    }

    /// Conecta numa task própria. `attempt` é 0 na primeira conexão e conta as reconexões.
    fn connect(self: &Arc<Self>, launch: Launch, timeouts: Timeouts, attempt: u32) {
        let server = Arc::downgrade(self);
        let config = self.config.clone();
        let answerers = self.answerers.clone();
        let task = tokio::spawn(async move {
            let mut attempt = attempt;
            let state = loop {
                if attempt > 0 {
                    tokio::time::sleep(backoff(attempt)).await;
                }
                let answerers = answerers.clone();
                match Box::pin(Connection::open(&config, &launch, timeouts, answerers)).await {
                    Ok(connection) => break State::Ready(Arc::new(connection)),
                    Err(reason) if attempt == 0 => break State::Failed(reason),
                    Err(reason) if attempt >= timeouts.max_reconnects => {
                        break State::Failed(format!(
                            "it gave up after {attempt} reconnection attempts: {reason}"
                        ));
                    }
                    Err(reason) => {
                        tracing::warn!(server = %config.name, %reason, attempt, "MCP reconnection failed");
                        attempt += 1;
                    }
                }
            };
            if let Some(server) = server.upgrade() {
                if matches!(state, State::Ready(_)) {
                    server.connected_once.store(true, Ordering::SeqCst);
                }
                server.state.send_replace(state);
            }
        });
        *lock(&self.task) = Some(task.abort_handle());
    }
}

/// O servidor `name` e a conexão dele, depois de ele terminar de conectar, ou, para a pessoa, por
/// que ele não está disponível.
pub async fn connected(
    servers: &Servers,
    name: &str,
) -> Result<(Arc<Server>, Arc<Connection>), String> {
    let server = servers
        .server(name)
        .ok_or_else(|| format!("o servidor MCP `{name}` não está declarado"))?;
    match servers.settle(&server).await {
        State::Ready(connection) => Ok((server, connection)),
        State::Failed(reason) => Err(format!(
            "o servidor MCP `{name}` não está conectado: {reason}"
        )),
        State::Connecting => Err(format!("o servidor MCP `{name}` ainda está conectando")),
    }
}

/// Até quando quem precisa das tools espera os servidores que ainda conectam: o prazo de conexão
/// a partir de agora, ou sem fim.
fn deadline(timeouts: Timeouts) -> Option<Instant> {
    timeouts.connect.map(|limit| Instant::now() + limit)
}

/// O erro de um servidor pedido pelo nome que não está declarado, com os que estão.
pub fn unknown_server(name: &str, declared: &[(String, State)]) -> String {
    let names: Vec<_> = declared
        .iter()
        .map(|(name, _)| format!("`{name}`"))
        .collect();
    format!(
        "There is no MCP server named `{name}`. The servers are: {}.",
        names.join(", ")
    )
}

/// A espera antes da reconexão de número `attempt`, contado de 1.
fn backoff(attempt: u32) -> Duration {
    FIRST_BACKOFF.saturating_mul(1 << attempt.saturating_sub(1).min(5))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
