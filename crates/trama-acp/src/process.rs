//! Um processo do agente: o grupo dele, a conexão ACP negociada, o fim do stderr e como ele acabou
//! (G06).

use std::collections::VecDeque;
use std::fmt;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use agent_client_protocol as acp;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1;
use agent_client_protocol::v2::{self, InitializeOutcome, schema};
use rustix::process::{Pid, Signal};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time;
use tokio_util::compat::{Compat, TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use trama_core::FailureCategory;

use crate::auth::AuthUpdates;
use crate::routes::Routes;
use crate::{API_KEY_ENV, AgentCommand, Deadlines, Error, Failure};

/// Quanto do fim do stderr do agente fica guardado para diagnóstico.
const STDERR_TAIL: usize = 16 * 1024;

/// Quanto o Trama espera o processo sair depois de o agente fechar o stdout, e o resto do stdout e
/// do stderr chegar depois de ele sair.
const GRACE: Duration = Duration::from_secs(2);

/// A versão do ACP que o agente negociou no `initialize` (H35).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// O ACP v1, de um agente que não fala o v2. O que só existe no v2 degrada sem erro.
    V1,
    /// O ACP v2, a versão que o Trama oferece primeiro (G01).
    V2,
}

impl Protocol {
    /// A outra versão que o Trama fala.
    const fn other(self) -> Self {
        match self {
            Self::V1 => Self::V2,
            Self::V2 => Self::V1,
        }
    }

    /// O número da versão no `initialize`.
    const fn number(self) -> u16 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
        }
    }
}

/// A conexão com o processo, na versão que ele negociou.
#[derive(Debug, Clone)]
pub enum Wire {
    V2(v2::ConnectionTo<acp::Agent>),
    /// Com o tradutor do que o agente manda para o formato do v2.
    V1(v1::ConnectionTo<acp::Agent>, Arc<crate::v1::Translator>),
}

/// O stdio do processo do agente, por onde a conexão fala.
pub type Transport = acp::ByteStreams<Compat<ChildStdin>, Compat<ChildStdout>>;

/// Por que o processo do agente subiu (G06).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartReason {
    /// O primeiro processo do agente.
    FirstUse,
    /// O processo anterior saiu ou a conexão com ele acabou.
    AfterFailure,
    /// Uma versão nova do agente foi instalada.
    Update,
    /// A versão nova não subiu, e o agente voltou à anterior.
    UpdateFailed,
    /// Uma sessão cancelada não fechou no prazo, e o Trama parou o processo anterior.
    CloseFailed,
    /// A pessoa entrou na conta, e o agente precisa ler a credencial nova.
    SignIn,
}

impl StartReason {
    /// Por que o Trama parou o processo anterior para subir um com este motivo.
    const fn why(self) -> &'static str {
        match self {
            Self::FirstUse => "para subi-lo do zero",
            Self::AfterFailure => "depois de uma falha",
            Self::Update => "para usar a versão nova",
            Self::UpdateFailed => "para voltar à versão anterior, porque a nova não subiu",
            Self::CloseFailed => "para parar o trabalho de uma sessão que não fechou",
            Self::SignIn => "para ele ler o login novo",
        }
    }
}

/// Como um processo do agente acabou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// O processo saiu.
    Exited(ExitStatus),
    /// O agente fechou o stdout e não saiu; o Trama matou o grupo.
    ConnectionEnded,
    /// O Trama parou o processo para subir outro com este motivo.
    Restarted(StartReason),
}

impl Ending {
    /// A falha do turno que estava aberto quando o processo acabou: o parcial fica (G06).
    pub(crate) fn failure(self) -> Failure {
        let message = match self {
            Self::Exited(status) => format!(
                "o processo do agente saiu {} antes de a resposta terminar. O parcial ficou, e \
                 nada foi reenviado.",
                Exit(status)
            ),
            Self::ConnectionEnded => "a conexão com o agente acabou antes de a resposta \
                                        terminar. O parcial ficou, e nada foi reenviado."
                .to_owned(),
            Self::Restarted(reason) => format!(
                "o Trama reiniciou o agente {}, o que encerrou esta resposta. O parcial ficou, e \
                 nada foi reenviado.",
                reason.why()
            ),
        };
        Failure::new(FailureCategory::Unknown, message)
    }

    /// Por que o próximo processo sobe.
    pub(crate) const fn next_start(self) -> StartReason {
        match self {
            Self::Restarted(reason) => reason,
            Self::Exited(_) | Self::ConnectionEnded => StartReason::AfterFailure,
        }
    }
}

/// Como um processo saiu, para a pessoa ler.
pub struct Exit(pub(crate) ExitStatus);

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.0.code(), self.0.signal()) {
            (Some(code), _) => write!(f, "com o código {code}"),
            (None, Some(signal)) => write!(f, "pelo sinal {signal}"),
            (None, None) => f.write_str("sem código de saída"),
        }
    }
}

/// O fim do stderr do agente.
#[derive(Debug, Default)]
pub struct StderrTail(Mutex<VecDeque<u8>>);

impl StderrTail {
    /// O que está guardado, como texto.
    pub(crate) fn text(&self) -> String {
        let mut tail = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(tail.make_contiguous()).into_owned()
    }

    fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn push(&self, bytes: &[u8]) {
        let mut tail = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        tail.extend(bytes);
        let excess = tail.len().saturating_sub(STDERR_TAIL);
        tail.drain(..excess);
    }
}

/// O grupo de processos do agente: ele e tudo o que subiu dentro dele.
#[derive(Debug, Clone)]
struct Group {
    leader: Option<Pid>,
    /// Depois de morto, o número do grupo pode passar a outro processo: mata uma vez só.
    killed: Arc<AtomicBool>,
}

impl Group {
    fn of(child: &Child) -> Self {
        let leader = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw);
        Self {
            leader,
            killed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Mata o grupo inteiro.
    fn kill(&self) {
        let Some(leader) = self.leader else {
            return;
        };
        if self.killed.swap(true, Ordering::SeqCst) {
            return;
        }
        match rustix::process::kill_process_group(leader, Signal::KILL) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => {}
            Err(error) => tracing::warn!("could not kill the ACP agent process group: {error}"),
        }
    }
}

/// Um processo do agente rodando, com a conexão já negociada.
#[derive(Debug)]
pub struct Process {
    pub(crate) wire: Wire,
    pub(crate) routes: Routes,
    pub(crate) deadlines: Deadlines,
    /// Por que este processo subiu.
    pub(crate) reason: StartReason,
    /// A resposta do `initialize`: versão, capabilities e métodos de login do agente. No ACP v1,
    /// só a versão do agente e os transportes MCP que ele anuncia, como `session.mcp` do v2.
    pub(crate) init: schema::InitializeResponse,
    ending: watch::Sender<Option<Ending>>,
    group: Group,
    driver: JoinHandle<()>,
    _installation: Option<crate::install::Installation>,
}

impl Drop for Process {
    fn drop(&mut self) {
        self.driver.abort();
        self.group.kill();
    }
}

/// Um processo que ainda não negociou o ACP: se o `initialize` não chega ao fim, o grupo morre.
struct Starting {
    group: Group,
    driver: Option<JoinHandle<()>>,
}

impl Starting {
    fn ready(mut self) -> Result<JoinHandle<()>, Error> {
        self.driver.take().ok_or(Error::Disconnected {
            method: "initialize",
        })
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(driver) = self.driver.take() {
            driver.abort();
            self.group.kill();
        }
    }
}

impl Process {
    /// Sobe o processo do agente num grupo próprio, com o ambiente do comando e sem a chave de
    /// API da Anthropic, e negocia o ACP no `initialize` (G06, H35). O stderr vai para `stderr`,
    /// e o estado do login que o agente notifica, para `auth`.
    ///
    /// O Trama oferece o v2, ou a versão que um processo anterior negociou (`protocol`). Quando
    /// o agente escolhe a outra, aquele processo só viu o `initialize` da primeira, cujas
    /// capabilities o v1 não lê: o Trama o encerra e sobe outro, que recebe o `initialize` da
    /// versão escolhida. Um agente que não fala nenhuma das duas é recusado com o motivo.
    pub(crate) async fn start(
        command: &AgentCommand,
        deadlines: Deadlines,
        reason: StartReason,
        stderr: Arc<StderrTail>,
        auth: AuthUpdates,
        installation: Option<crate::install::Installation>,
        protocol: Option<Protocol>,
    ) -> Result<Arc<Self>, Error> {
        let launch = |protocol| Launch {
            command,
            deadlines,
            reason,
            stderr: stderr.clone(),
            auth: auth.clone(),
            installation: installation.clone(),
            protocol,
        };
        let versions = match protocol {
            Some(Protocol::V1) => [Protocol::V1, Protocol::V2],
            Some(Protocol::V2) | None => [Protocol::V2, Protocol::V1],
        };
        let mut chosen = versions[0];
        for version in versions {
            if let Some(process) = launch(version).run().await? {
                return Ok(process);
            }
            chosen = version.other();
            tracing::info!(?chosen, "the ACP agent selected the other protocol version");
        }
        Err(Error::UnsupportedProtocol {
            selected: chosen.number(),
        })
    }

    /// A versão do ACP que o processo negociou.
    pub(crate) const fn protocol(&self) -> Protocol {
        match self.wire {
            Wire::V2(_) => Protocol::V2,
            Wire::V1(..) => Protocol::V1,
        }
    }

    /// A conexão do ACP v1, quando o processo fala o v1.
    pub(crate) const fn v1(&self) -> Option<&v1::ConnectionTo<acp::Agent>> {
        match &self.wire {
            Wire::V1(connection, _) => Some(connection),
            Wire::V2(_) => None,
        }
    }

    /// Recusa um método que só existe no ACP v2 quando o processo fala o v1.
    pub(crate) const fn require_v2(&self, method: &'static str) -> Result<(), Error> {
        match self.wire {
            Wire::V2(_) => Ok(()),
            Wire::V1(..) => Err(Error::NotInV1 { method }),
        }
    }

    /// Envia um pedido e associa a falha ao método que o originou.
    pub(crate) async fn request<R: acp::JsonRpcRequest>(
        &self,
        method: &'static str,
        request: R,
    ) -> Result<R::Response, Error> {
        let response = match &self.wire {
            Wire::V2(connection) => connection.send_request(request).block_task().await,
            Wire::V1(connection, _) => connection.send_request(request).block_task().await,
        };
        response.map_err(|error| Error::from_acp(method, error))
    }

    /// Instala a sessão na ordem do fio, antes das notificações seguintes à resposta.
    pub(crate) async fn request_map<R, T>(
        &self,
        method: &'static str,
        request: R,
        map: impl FnOnce(R::Response) -> T + Send + 'static,
    ) -> Result<T, Error>
    where
        R: acp::JsonRpcRequest,
        T: Send + 'static,
    {
        let (sender, receiver) = oneshot::channel();
        self.send_ordered(request, move |response| {
            let _ = sender.send(response.map(map));
        })
        .map_err(|error| Error::from_acp(method, error))?;
        receiver
            .await
            .map_err(|_| Error::Disconnected { method })?
            .map_err(|error| Error::from_acp(method, error))
    }

    /// Envia um pedido e entrega a resposta a `deliver` na ordem do fio, antes das notificações
    /// que chegam depois dela. Devolve o jeito de cancelar o pedido com `$/cancel_request`.
    pub(crate) fn send_ordered<R: acp::JsonRpcRequest>(
        &self,
        request: R,
        deliver: impl FnOnce(Result<R::Response, acp::Error>) + Send + 'static,
    ) -> Result<acp::RequestCancellationHandle, acp::Error> {
        let on_result = move |response| {
            deliver(response);
            std::future::ready(Ok(()))
        };
        match &self.wire {
            Wire::V2(connection) => {
                let request = connection.prepare_request(request);
                let cancellation = request.cancellation_handle();
                request.on_receiving_result(on_result)?;
                Ok(cancellation)
            }
            Wire::V1(connection, _) => {
                let request = connection.prepare_request(request);
                let cancellation = request.cancellation_handle();
                request.on_receiving_result(on_result)?;
                Ok(cancellation)
            }
        }
    }

    /// Manda uma notificação ao agente.
    pub(crate) fn notify<N: acp::JsonRpcNotification>(
        &self,
        notification: N,
    ) -> Result<(), acp::Error> {
        match &self.wire {
            Wire::V2(connection) => connection.send_notification(notification),
            Wire::V1(connection, _) => connection.send_notification(notification),
        }
    }

    /// O tradutor do que o agente do ACP v1 manda, quando o processo fala o v1.
    pub(crate) fn translator(&self) -> Option<&crate::v1::Translator> {
        match &self.wire {
            Wire::V1(_, translator) => Some(translator),
            Wire::V2(_) => None,
        }
    }

    /// Se o processo já acabou.
    pub(crate) fn has_ended(&self) -> bool {
        self.ending.borrow().is_some()
    }

    /// Como o processo acabou, se já acabou.
    pub(crate) fn ended(&self) -> Option<Ending> {
        *self.ending.borrow()
    }

    /// Espera o processo acabar e diz como.
    pub(crate) async fn ending(&self) -> Ending {
        let mut ending = self.ending.subscribe();
        match ending.wait_for(Option::is_some).await {
            Ok(ending) => ending.unwrap_or(Ending::ConnectionEnded),
            // O `Process` guarda o sender: o canal não fecha enquanto há quem pergunte.
            Err(_) => Ending::ConnectionEnded,
        }
    }

    /// Para o processo, que acaba como `ending`, e mata o grupo inteiro. Os turnos abertos
    /// terminam com esse motivo.
    pub(crate) fn terminate(&self, ending: Ending) {
        record(&self.ending, ending);
        self.group.kill();
    }
}

/// Guarda como o processo acabou, se ninguém guardou antes.
fn record(ending: &watch::Sender<Option<Ending>>, observed: Ending) {
    ending.send_if_modified(|ending| {
        if ending.is_some() {
            return false;
        }
        *ending = Some(observed);
        true
    });
}

/// O `initialize` do Trama: ACP v2, só login por terminal e elicitation em form e url (G01).
fn initialize_request() -> schema::InitializeRequest {
    let info = schema::Implementation::new("trama", env!("CARGO_PKG_VERSION")).title("Trama");
    let capabilities = schema::ClientCapabilities::new()
        .auth(
            schema::ClientAuthCapabilities::new().terminal(schema::TerminalAuthCapabilities::new()),
        )
        .elicitation(
            schema::ElicitationCapabilities::new()
                .form(schema::ElicitationFormCapabilities::new())
                .url(schema::ElicitationUrlCapabilities::new()),
        );
    schema::InitializeRequest::new(ProtocolVersion::V2, info).capabilities(capabilities)
}

/// A falha do `initialize` do v2. Uma versão que o Trama não fala, nem v1 nem v2, chega como
/// pedido inválido com a versão na explicação. Na resposta com uma versão desconhecida, o erro
/// local diz primeiro a que o agente escolheu (`... version {dele}; this endpoint ...` ou
/// `... version {dele} in initialize response`); na recusa do pedido pelo agente, a primeira é a
/// que o Trama pediu, e a que ele fala vem no fim (`... only supports ACP protocol version
/// {dele}`).
fn initialize_error(error: acp::Error) -> Error {
    let selected = unsupported_version(&error).and_then(|rest| {
        if let Some(chosen) = rest.strip_suffix(" in initialize response") {
            return chosen.parse().ok();
        }
        let first = rest.split([';', ' ']).next()?.parse().ok();
        match first {
            Some(first) if first == Protocol::V2.number() && rest.contains("only supports") => {
                rest.rsplit(' ').next()?.parse().ok()
            }
            other => other,
        }
    });
    match selected {
        Some(selected) => Error::UnsupportedProtocol { selected },
        None => Error::from_acp("initialize", error),
    }
}

/// O resto da explicação do erro depois de "unsupported ACP protocol version ", quando é esse o
/// erro: o agente não fala a versão pedida no `initialize`.
fn unsupported_version(error: &acp::Error) -> Option<&str> {
    if error.code != acp::ErrorCode::INVALID_REQUEST {
        return None;
    }
    error
        .data
        .as_ref()?
        .as_str()?
        .strip_prefix("unsupported ACP protocol version ")
}

/// Se o erro do `initialize` do v1 é a versão não negociada: o agente recusou a pedida, ou a
/// resposta dele negociou outra e a conexão não pôde usá-la.
fn version_refused(error: &acp::Error) -> bool {
    if unsupported_version(error).is_some() {
        return true;
    }
    error.code == acp::ErrorCode::INVALID_REQUEST
        && error
            .data
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .is_some_and(|data| data.starts_with("required ACP protocol version "))
}

/// A conexão caiu antes do `initialize`.
const INITIALIZE_LOST: Error = Error::Disconnected {
    method: "initialize",
};

/// Um processo que sobe numa versão do ACP.
struct Launch<'a> {
    command: &'a AgentCommand,
    deadlines: Deadlines,
    reason: StartReason,
    stderr: Arc<StderrTail>,
    auth: AuthUpdates,
    installation: Option<crate::install::Installation>,
    protocol: Protocol,
}

impl Launch<'_> {
    /// Sobe o processo e negocia a versão. `None` quando o agente escolheu a outra versão: o
    /// processo já morreu, e o Trama sobe outro nela.
    async fn run(self) -> Result<Option<Arc<Process>>, Error> {
        let command = self.command;
        let spawn_failed = |source| Error::Spawn {
            program: command.program.clone(),
            source,
        };
        let mut child = Command::new(&command.program)
            .args(&command.args)
            .env_clear()
            .envs(command.env.iter().filter(|(key, _)| *key != API_KEY_ENV))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(spawn_failed)?;
        let group = Group::of(&child);
        let pipe = |name: &str| {
            spawn_failed(std::io::Error::other(format!(
                "o processo do agente não abriu o pipe de {name}"
            )))
        };
        let stdin = child.stdin.take().ok_or_else(|| pipe("stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| pipe("stdout"))?;
        let child_stderr = child.stderr.take().ok_or_else(|| pipe("stderr"))?;
        let transport = acp::ByteStreams::new(stdin.compat_write(), stdout.compat());
        self.stderr.clear();
        let stderr = tokio::spawn(keep_tail(child_stderr, self.stderr.clone()));

        let routes = Routes::default();
        let (ending, _) = watch::channel(None);
        let (ready, connected) = oneshot::channel();
        let connection: ConnectionFuture = match self.protocol {
            Protocol::V2 => Box::pin(connect_v2(
                transport,
                routes.clone(),
                self.auth.clone(),
                ready,
            )),
            Protocol::V1 => Box::pin(crate::v1::connect(transport, routes.clone(), ready)),
        };
        let driver = tokio::spawn(drive(Driver {
            connection,
            routes: routes.clone(),
            child,
            stderr,
            group: group.clone(),
            ending: ending.clone(),
        }));
        // Se o `initialize` falha, o grupo morre com o `Starting`.
        let starting = Starting {
            group: group.clone(),
            driver: Some(driver),
        };
        let wire = connected.await.map_err(|_| INITIALIZE_LOST)?;
        let Some(init) = initialize(&wire).await? else {
            return Ok(None);
        };
        if command.verify_version
            && !semver::Version::parse(&init.info.version)
                .is_ok_and(|version| version >= crate::install::minimum_version())
        {
            return Err(Error::AdapterTooOld {
                reported: init.info.version,
            });
        }
        Ok(Some(Arc::new(Process {
            wire,
            routes,
            deadlines: self.deadlines,
            reason: self.reason,
            init,
            ending,
            group,
            driver: starting.ready()?,
            _installation: self.installation,
        })))
    }
}

/// Negocia o ACP na conexão. `None` quando o agente não quis a versão que a conexão ofereceu: o
/// Trama sobe outro processo na versão que ele escolheu.
async fn initialize(wire: &Wire) -> Result<Option<schema::InitializeResponse>, Error> {
    match wire {
        Wire::V2(connection) => {
            let outcome = connection
                .send_initialize(initialize_request())
                .block_task()
                .await
                .map_err(initialize_error)?;
            match outcome {
                InitializeOutcome::Initialized(init) => Ok(Some(init)),
                // Abaixo do v2, o SDK só conhece o v1.
                _ => Ok(None),
            }
        }
        Wire::V1(connection, _) => {
            let init = match connection
                .send_request(crate::v1::initialize_request())
                .block_task()
                .await
            {
                Ok(init) => init,
                // O agente não quis o v1: ele fala outra versão. Uma resposta que escolhe
                // outra versão a conexão recusa antes, com o mesmo desfecho.
                Err(error) if version_refused(&error) => return Ok(None),
                Err(error) => return Err(Error::from_acp("initialize", error)),
            };
            Ok(Some(crate::v1::initialized(init)))
        }
    }
}

/// A conexão rodando até o processo sair ou o agente fechar o stdout.
type ConnectionFuture = std::pin::Pin<Box<dyn Future<Output = Result<(), acp::Error>> + Send>>;

/// Fala o ACP v2 com o processo: os pedidos de permissão e elicitation vão às rotas, e as
/// notificações, às rotas e ao estado do login.
async fn connect_v2(
    transport: Transport,
    routes: Routes,
    auth: AuthUpdates,
    ready: oneshot::Sender<Wire>,
) -> Result<(), acp::Error> {
    let notifications = routes.clone();
    let permissions = routes.clone();
    let elicitations = routes;
    // Os handlers rodam dentro do loop da conexão: eles só repassam o pedido ao turno, que
    // responde quando quem chama decide.
    acp::Client
        .v2()
        .name("trama")
        .on_receive_request(
            async move |request: schema::RequestPermissionRequest,
                        responder: v2::Responder<schema::RequestPermissionResponse>,
                        _: v2::ConnectionTo<acp::Agent>| {
                permissions.permission(request, responder);
                Ok(())
            },
            acp::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: schema::CreateElicitationRequest,
                        responder: v2::Responder<schema::CreateElicitationResponse>,
                        _: v2::ConnectionTo<acp::Agent>| {
                elicitations.elicitation(request, responder);
                Ok(())
            },
            acp::on_receive_request!(),
        )
        .on_receive_notification(
            async move |notification: acp::UntypedMessage, _: v2::ConnectionTo<acp::Agent>| {
                if notification.method() == crate::notifications::AUTH_STATUS_UPDATE {
                    auth.notify(notification.params);
                } else {
                    notifications.handle_notification(notification);
                }
                Ok(())
            },
            acp::on_receive_notification!(),
        )
        .connect_with(transport, async move |connection| {
            let _ = ready.send(Wire::V2(connection.clone()));
            connection.incoming_closed().await;
            Ok(())
        })
        .await
}

/// Lê o stderr do agente até o fim, guardando só o fim dele.
async fn keep_tail(mut stderr: ChildStderr, tail: Arc<StderrTail>) {
    let mut buffer = [0; 4096];
    while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
        tail.push(&buffer[..read]);
    }
}

/// O que a task da conexão precisa.
struct Driver {
    connection: ConnectionFuture,
    routes: Routes,
    child: Child,
    stderr: JoinHandle<()>,
    group: Group,
    ending: watch::Sender<Option<Ending>>,
}

/// Roda a conexão até o processo sair ou o agente fechar o stdout. Guarda como o processo acabou
/// logo que o recolhe, antes de qualquer espera: quem vê que ele saiu já o acha encerrado, e o
/// próximo uso do agente sobe outro. Então espera o resto da saída, mata o que sobrou do grupo e
/// derruba as rotas: os turnos abertos terminam.
async fn drive(driver: Driver) {
    let Driver {
        mut connection,
        routes,
        mut child,
        stderr,
        group,
        ending,
    } = driver;
    let exited = tokio::select! {
        ended = &mut connection => {
            if let Err(error) = ended {
                tracing::debug!("ACP connection ended: {error}");
            }
            None
        }
        status = child.wait() => Some(status),
    };
    let drained = exited.is_none();
    let status = match exited {
        None => time::timeout(GRACE, child.wait()).await.ok(),
        Some(status) => Some(status),
    };
    let observed = match status {
        Some(Ok(status)) => Ending::Exited(status),
        Some(Err(error)) => {
            tracing::debug!("could not wait for the ACP agent process: {error}");
            Ending::ConnectionEnded
        }
        None => Ending::ConnectionEnded,
    };
    record(&ending, observed);
    if !drained {
        // O que o agente escreveu antes de sair ainda pode estar no pipe.
        let _ = time::timeout(GRACE, &mut connection).await;
    }
    group.kill();
    // O stderr fecha quando o último processo do grupo sai.
    let _ = time::timeout(GRACE, stderr).await;
    routes.disconnect();
}
