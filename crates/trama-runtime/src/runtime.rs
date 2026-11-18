//! O runtime de uma instância: o banco, os providers e os turnos em execução.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use trama_core::{CheckoutId, Clock, LeaseOwnerId, ModelRef, ThreadId, Turn, WorkspaceId};
use trama_db::{Opened, WorkspaceAvailability};

use crate::bridge::Bridge;
use crate::model;
use crate::options::LeaseTiming;
use crate::provider_turn::TurnSettings;
use crate::providers::Providers;
use crate::settings;
use crate::{
    ChosenModel, Instance, ModelSpec, Options, Prompt, RuntimeError, Settings, TurnHandle,
    provider_turn,
};

/// O motor de uma instância do Trama. Os clones dividem o mesmo banco.
#[derive(Debug, Clone)]
pub struct Runtime {
    inner: Arc<Inner>,
}

/// A pasta do Trama na raiz do workspace, onde ficam as settings dele.
const WORKSPACE_DIR: &str = ".trama";

/// O que os turnos em execução dividem com o runtime.
#[derive(Debug)]
pub struct Inner {
    pub instance: Instance,
    pub db: Bridge,
    pub providers: Providers,
    /// A pasta home das instruções pessoais e das chaves do CLI do `OpenCode`, se há uma.
    pub home: Option<PathBuf>,
    pub flush_interval: Duration,
    /// O dono das reservas dos turnos que este runtime executa (H10).
    pub owner: LeaseOwnerId,
    pub lease: LeaseTiming,
    /// O relógio do banco, que diz quando um turno em `waiting` volta.
    pub clock: Arc<dyn Clock>,
    pub resume_check: Duration,
}

/// O workspace aberto num diretório.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceOpened {
    /// O workspace, o checkout aberto, os repositórios e os avisos da abertura.
    pub opened: Opened,
    /// Se o diretório não pertencia a nenhum workspace e virou um workspace novo (H29).
    pub created: bool,
}

impl Inner {
    /// O modelo do último turno da thread.
    pub async fn thread_model(&self, thread: ThreadId) -> Result<Option<ModelRef>, RuntimeError> {
        self.db
            .run(move |db| {
                let transcript = db.load_transcript(thread)?;
                Ok(transcript
                    .turns
                    .last()
                    .map(|record| record.turn.model.clone()))
            })
            .await
    }

    /// As settings da instância com as do workspace nesta raiz.
    pub fn settings(&self, workspace_root: Option<&Path>) -> Result<Settings, RuntimeError> {
        let workspace =
            workspace_root.map(|root| root.join(WORKSPACE_DIR).join(settings::FILE_NAME));
        Ok(Settings::load(
            std::iter::once(self.instance.settings()).chain(workspace),
        )?)
    }
}

impl Runtime {
    /// Abre o runtime da instância com as opções padrão: o relógio do sistema e as variáveis de
    /// ambiente do processo.
    pub async fn open(instance: Instance) -> Result<Self, RuntimeError> {
        Self::open_with(instance, Options::default()).await
    }

    /// Abre o runtime da instância: cria o diretório dela se falta e abre o banco `trama.db`
    /// nele, migrado até a versão deste binário.
    pub async fn open_with(instance: Instance, options: Options) -> Result<Self, RuntimeError> {
        instance.prepare()?;
        let db = Bridge::open(instance.database(), Arc::clone(&options.clock)).await?;
        let providers = Providers::new(
            &instance,
            options.env,
            options.keys,
            options.home.as_deref(),
        );
        Ok(Self {
            inner: Arc::new(Inner {
                instance,
                db,
                providers,
                home: options.home,
                flush_interval: options.flush_interval,
                owner: LeaseOwnerId::new(),
                lease: options.lease,
                clock: options.clock,
                resume_check: options.resume_check,
            }),
        })
    }

    /// A instância do runtime.
    pub fn instance(&self) -> &Instance {
        &self.inner.instance
    }

    /// O dono com que este runtime reserva os turnos que executa (H10); cada runtime aberto tem o
    /// seu.
    pub fn lease_owner(&self) -> LeaseOwnerId {
        self.inner.owner
    }

    /// Encerra o turno aberto da thread se a reserva dele venceu, como o de um processo que
    /// morreu (H10): o turno termina `failed` (`internal`, "interrompido") com o parcial que já
    /// estava gravado, e a fila da thread abre o turno seguinte. Devolve o turno encerrado.
    ///
    /// Quem vai mandar um prompt a uma thread existente chama isto antes, para a thread não ficar
    /// presa num turno sem dono.
    pub async fn close_expired_turn(&self, thread: ThreadId) -> Result<Option<Turn>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.close_expired_turn(thread))
            .await
    }

    /// O workspace do diretório (H29): o do marcador do diretório ou o que o contém. Sem nenhum,
    /// o diretório vira um workspace novo, com o marcador gravado.
    pub async fn open_workspace(
        &self,
        dir: impl Into<PathBuf>,
    ) -> Result<WorkspaceOpened, RuntimeError> {
        let dir = dir.into();
        self.inner
            .db
            .run(move |db| {
                let created = db.workspace_availability(&dir)? == WorkspaceAvailability::Create;
                let opened = db.open_workspace(&dir)?;
                Ok(WorkspaceOpened { opened, created })
            })
            .await
    }

    /// As settings do workspace: as da instância, sobrescritas chave por chave pelas do
    /// `.trama/settings.json` da raiz do workspace (H31).
    pub async fn settings(&self, workspace: WorkspaceId) -> Result<Settings, RuntimeError> {
        let root = self
            .inner
            .db
            .run(move |db| db.workspace_root(workspace))
            .await?;
        self.inner.settings(root.as_deref())
    }

    /// O modelo que um turno no workspace usaria (H17): o pedido, senão o do último turno da
    /// thread, senão o das settings do workspace, senão o padrão do primeiro provider com
    /// credencial.
    pub async fn choose_model(
        &self,
        workspace: WorkspaceId,
        thread: Option<ThreadId>,
        requested: Option<ModelSpec>,
    ) -> Result<ChosenModel, RuntimeError> {
        let settings = self.settings(workspace).await?;
        let thread_model = match thread {
            Some(thread) => self.inner.thread_model(thread).await?,
            None => None,
        };
        model::choose(&self.inner.providers, &settings, thread_model, requested).await
    }

    /// Abre uma thread nova no checkout e começa nela um turno com o prompt (H03), no modelo
    /// pedido no prompt ou no das settings do workspace.
    ///
    /// Um provider ou um modelo que não existe é recusado antes de a thread nascer. Sem o
    /// catálogo do provider, como sem credencial, o turno termina `failed` com a falha.
    pub async fn start_thread(
        &self,
        checkout: CheckoutId,
        prompt: Prompt,
    ) -> Result<TurnHandle, RuntimeError> {
        let requested = prompt.model().cloned();
        let content = prompt.into_content();
        let root = self
            .inner
            .db
            .run(move |db| {
                let checkout = db.checkout(checkout)?;
                db.workspace_root(checkout.workspace_id)
            })
            .await?;
        let settings = self.inner.settings(root.as_deref())?;
        let turn_settings = TurnSettings::read(&settings)?;
        let chosen = model::choose(&self.inner.providers, &settings, None, requested).await?;
        let prepared = model::prepare(&self.inner.providers, &settings, &chosen.spec).await?;
        let model = chosen.spec.model_ref();
        let turn = self
            .inner
            .db
            .run(move |db| {
                let thread = db.create_thread(checkout, None)?;
                let submitted =
                    db.submit_prompt(thread.id, content, model, thread.mutation_version)?;
                Ok(submitted.turn())
            })
            .await?
            // Uma thread que acabou de nascer não tem turno aberto para o prompt entrar na fila.
            .ok_or(RuntimeError::Stopped)?
            .0;
        Ok(provider_turn::spawn(
            Arc::clone(&self.inner),
            turn,
            prepared,
            turn_settings,
        ))
    }
}
