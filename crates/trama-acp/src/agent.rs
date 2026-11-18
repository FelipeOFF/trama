//! O processo do agente e a conexão ACP v2 com ele.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use agent_client_protocol as acp;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::{self, InitializeOutcome, schema};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use trama_core::ThreadId;

use crate::auth::{self, AuthStatus};
use crate::routes::Routes;
use crate::session::Session;
use crate::{AgentCommand, Error, meta};

/// Um agente ACP rodando: o processo e a conexão já negociada em ACP v2.
///
/// Clonar é barato e compartilha o processo. Quando o último clone e a última [`Session`] dele
/// saem de cena, o processo é morto.
#[derive(Debug, Clone)]
pub struct Agent {
    pub(crate) shared: Arc<Shared>,
    /// A resposta do `initialize`: versão, capabilities e métodos de login do agente.
    pub(crate) init: Arc<schema::InitializeResponse>,
}

/// O que o agente e as sessões dele compartilham.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) connection: v2::ConnectionTo<acp::Agent>,
    pub(crate) routes: Routes,
    /// O comando que subiu o processo, para o login por terminal e o reinício depois dele.
    pub(crate) command: AgentCommand,
    /// O último estado do login que o agente informou (G11).
    pub(crate) auth: watch::Sender<AuthStatus>,
    /// Morre junto com o valor (`kill_on_drop`).
    _child: Child,
    driver: JoinHandle<()>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl Agent {
    /// Sobe o processo do agente e negocia o ACP v2 no `initialize` (G01).
    ///
    /// Precisa ser chamado dentro de um runtime tokio: a conexão roda numa task própria.
    pub async fn start(command: AgentCommand) -> Result<Agent, Error> {
        let mut child = Command::new(&command.program)
            .args(&command.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|source| Error::Spawn {
                program: command.program.clone(),
                source,
            })?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let transport = acp::ByteStreams::new(stdin.compat_write(), stdout.compat());

        let routes = Routes::default();
        let auth = watch::Sender::new(AuthStatus::UNKNOWN);
        let (ready, connected) = oneshot::channel();
        let driver = tokio::spawn(drive(transport, routes.clone(), auth.clone(), ready));
        let connection = connected.await.map_err(|_| Error::Disconnected {
            method: "initialize",
        })?;
        let shared = Arc::new(Shared {
            connection,
            routes,
            command,
            auth,
            _child: child,
            driver,
        });

        let outcome = shared
            .connection
            .send_initialize(initialize_request())
            .block_task()
            .await
            .map_err(|error| Error::from_acp("initialize", error))?;
        match outcome {
            InitializeOutcome::Initialized(init) => Ok(Agent {
                shared,
                init: Arc::new(init),
            }),
            InitializeOutcome::LowerVersion(mismatch) => Err(Error::UnsupportedProtocol {
                selected: mismatch.selected().as_u16(),
            }),
            // O SDK só conhece as duas; uma nova seria outra versão que o Trama não fala.
            _ => Err(Error::UnsupportedProtocol { selected: 0 }),
        }
    }

    /// A versão que o agente informou no `initialize`.
    pub fn version(&self) -> &str {
        &self.init.info.version
    }

    /// Abre uma sessão para a thread no checkout montado dela (G04, G10).
    pub async fn new_session(&self, thread: ThreadId, checkout: &Path) -> Result<Session, Error> {
        let request = schema::NewSessionRequest::new(checkout.to_path_buf())
            .meta(meta::session(thread, checkout));
        let response = self
            .shared
            .connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|error| Error::from_acp("session/new", error))?;
        Ok(Session::new(response.session_id, self.shared.clone()))
    }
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

/// Roda a conexão até o agente fechar o stdout. Quando ela acaba, os turnos abertos ficam sem
/// rota e terminam.
async fn drive(
    transport: impl acp::ConnectTo<acp::Client> + 'static,
    routes: Routes,
    auth: watch::Sender<AuthStatus>,
    ready: oneshot::Sender<v2::ConnectionTo<acp::Agent>>,
) {
    let notifications = routes.clone();
    let permissions = routes.clone();
    let elicitations = routes.clone();
    // Os handlers rodam dentro do loop da conexão: eles só repassam o pedido ao turno, que
    // responde quando quem chama decide.
    let ended = acp::Client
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
                if notification.method() == auth::STATUS_UPDATE {
                    auth::deliver(&auth, notification.params);
                } else {
                    notifications.deliver(notification);
                }
                Ok(())
            },
            acp::on_receive_notification!(),
        )
        .connect_with(transport, async move |connection| {
            let _ = ready.send(connection.clone());
            connection.incoming_closed().await;
            Ok(())
        })
        .await;
    if let Err(error) = ended {
        tracing::debug!("ACP connection ended: {error}");
    }
    routes.disconnect();
}
