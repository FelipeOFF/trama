//! O cliente de um ambiente (J31, R20): o transporte, o `trama-remote` instalado e a sessão com
//! ele, já com o `initialize`, que se refaz sozinha quando cai.
//!
//! Uma sessão que cai é reaberta uma vez, pela mestra viva ou por uma mestra nova, com o mesmo
//! `initialize`. A chamada que estava em andamento nunca é reenviada: ela volta como
//! [`Error::Dropped`], porque o efeito dela do lado de lá é desconhecido, e as seguintes usam a
//! sessão nova. A reconexão confere o hash do binário antes de rodá-lo, como a primeira conexão.
//! Se a reconexão também falha, a chamada volta como [`Error::Unavailable`], sem uma
//! segunda tentativa naquela chamada. Cada reconexão deixa um aviso em [`Client::take_notices`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use trama_remote_protocol::{InitializeParams, InitializeResult};

use crate::error::Error;
use crate::install::{Installed, install};
use crate::session::Session;
use crate::transport::Transport;

/// O cliente de um ambiente.
#[derive(Debug)]
pub struct Client {
    transport: Transport,
    /// De onde o binário saiu e a versão dele, para a reconexão conferir o hash de novo.
    binaries: PathBuf,
    version: String,
    installed: Installed,
    params: InitializeParams,
    current: Mutex<Current>,
    notices: StdMutex<Vec<String>>,
}

/// A sessão aberta e o que o `initialize` dela respondeu.
#[derive(Debug)]
struct Current {
    session: Arc<Session>,
    initialized: InitializeResult,
}

impl Client {
    /// Conecta ao ambiente, envia o `trama-remote` da `version` quando falta ou quando o hash não
    /// bate, abre a sessão e faz o `initialize` com `params`. Sem raiz em `params`, o checkout é o
    /// home do lado de lá.
    pub async fn connect(
        transport: Transport,
        binaries: &Path,
        version: &str,
        params: InitializeParams,
    ) -> Result<Self, Error> {
        let installed = install(&transport, binaries, version).await?;
        let current = open(&transport, &installed, &resolved(&params, &installed)).await?;
        Ok(Self {
            transport,
            binaries: binaries.to_path_buf(),
            version: version.to_owned(),
            installed,
            params,
            current: Mutex::new(current),
            notices: StdMutex::default(),
        })
    }

    pub const fn transport(&self) -> &Transport {
        &self.transport
    }

    pub const fn installed(&self) -> &Installed {
        &self.installed
    }

    /// Os parâmetros com que o cliente foi criado, como os que a próxima conferência monta de
    /// novo para conferir se a sessão ainda vale; a raiz vazia é o home do lado de lá.
    pub const fn params(&self) -> &InitializeParams {
        &self.params
    }

    /// O que o `initialize` da sessão aberta respondeu.
    pub async fn initialized(&self) -> InitializeResult {
        self.current.lock().await.initialized.clone()
    }

    /// Se a sessão aberta já fechou; a próxima chamada a reabre.
    pub fn is_closed(&self) -> bool {
        self.current
            .try_lock()
            .is_ok_and(|current| current.session.is_closed())
    }

    /// Os avisos de reconexão desde a última leitura.
    pub fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut *self.notices.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Manda o pedido na sessão aberta e espera a resposta. Uma sessão que já fechou é reaberta
    /// antes; uma que cai com o pedido em andamento é reaberta depois, e o pedido volta como erro.
    pub async fn call<R: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<R, Error> {
        self.call_until(method, params, std::future::pending())
            .await
    }

    /// Como [`Client::call`], e, quando `cancelled` termina antes da resposta, o pedido recebe o
    /// cancelamento do protocolo, e a espera segue pela resposta do cancelamento.
    pub async fn call_until<R: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        cancelled: impl Future<Output = ()>,
    ) -> Result<R, Error> {
        let session = self.session(method).await?;
        match session.request_until(method, params, cancelled).await {
            Err(Error::Session { .. }) if session.is_closed() => {
                Err(match self.reconnect(&session).await {
                    Ok(()) => Error::Dropped {
                        name: self.transport.name().to_owned(),
                        method: method.to_owned(),
                    },
                    Err(error) => self.unavailable(method, true, &error),
                })
            }
            answered => answered,
        }
    }

    /// Encerra a sessão aberta.
    pub async fn shutdown(&self) {
        let session = Arc::clone(&self.current.lock().await.session);
        session.shutdown().await;
    }

    /// A sessão aberta, reaberta antes do pedido quando ela já fechou.
    async fn session(&self, method: &str) -> Result<Arc<Session>, Error> {
        let session = Arc::clone(&self.current.lock().await.session);
        if !session.is_closed() {
            return Ok(session);
        }
        self.reconnect(&session)
            .await
            .map_err(|error| self.unavailable(method, false, &error))?;
        Ok(Arc::clone(&self.current.lock().await.session))
    }

    /// Reabre a sessão que caiu, a menos que outra chamada já a tenha reaberto.
    async fn reconnect(&self, fallen: &Arc<Session>) -> Result<(), Error> {
        let mut current = self.current.lock().await;
        if !Arc::ptr_eq(&current.session, fallen) {
            return Ok(());
        }
        // O binário pode ter mudado do lado de lá desde a conexão: o hash é conferido antes de
        // ele rodar de novo, e ele é reenviado se não bate (J12).
        let installed = install(&self.transport, &self.binaries, &self.version).await?;
        *current = open(
            &self.transport,
            &installed,
            &resolved(&self.params, &installed),
        )
        .await?;
        drop(current);
        self.notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!(
                "a conexão com o ambiente `{}` caiu, e o Trama reconectou",
                self.transport.name()
            ));
        Ok(())
    }

    fn unavailable(&self, method: &str, in_flight: bool, error: &Error) -> Error {
        Error::Unavailable {
            name: self.transport.name().to_owned(),
            method: method.to_owned(),
            in_flight,
            detail: error.to_string(),
        }
    }
}

/// Abre a sessão com o `trama-remote` instalado e faz o `initialize`, conferindo que o binário que
/// respondeu é o enviado.
async fn open(
    transport: &Transport,
    installed: &Installed,
    params: &InitializeParams,
) -> Result<Current, Error> {
    let session = Session::open(transport, installed).await?;
    let initialized = session.initialize(params).await?;
    if initialized.sha256 != installed.sha256 {
        session.shutdown().await;
        return Err(Error::Session {
            name: transport.name().to_owned(),
            detail: format!(
                "o trama-remote que respondeu tem o SHA-256 {}, e o enviado {}",
                initialized.sha256, installed.sha256
            ),
        });
    }
    Ok(Current {
        session: Arc::new(session),
        initialized,
    })
}

/// O `initialize` com a raiz resolvida: sem raiz, o checkout é o home do lado de lá. Guardar os
/// parâmetros como vieram, com a raiz vazia, é o que deixa a conferência comparar a sessão com os
/// parâmetros que ela monta de novo.
fn resolved(params: &InitializeParams, installed: &Installed) -> InitializeParams {
    let mut params = params.clone();
    if params.root.as_os_str().is_empty() {
        params.root = installed.home.clone().into();
    }
    params
}
