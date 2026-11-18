//! O runtime de uma instância: o banco, os providers e os turnos em execução.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use trama_core::CheckoutId;
use trama_db::{Opened, WorkspaceAvailability};

use crate::bridge::Bridge;
use crate::model::{self, Providers};
use crate::{Instance, Options, Prompt, RuntimeError, TurnHandle, provider_turn};

/// O motor de uma instância do Trama. Os clones dividem o mesmo banco.
#[derive(Debug, Clone)]
pub struct Runtime {
    inner: Arc<Inner>,
}

/// O que os turnos em execução dividem com o runtime.
#[derive(Debug)]
pub struct Inner {
    pub instance: Instance,
    pub db: Bridge,
    pub providers: Providers,
    /// A pasta home das instruções pessoais, se há uma.
    pub home: Option<PathBuf>,
    pub flush_interval: Duration,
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
        let db = Bridge::open(instance.database(), options.clock).await?;
        let providers = Providers::new(&instance, options.env);
        Ok(Self {
            inner: Arc::new(Inner {
                instance,
                db,
                providers,
                home: options.home,
                flush_interval: options.flush_interval,
            }),
        })
    }

    /// A instância do runtime.
    pub fn instance(&self) -> &Instance {
        &self.inner.instance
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

    /// Abre uma thread nova no checkout e começa nela um turno com o prompt (H03).
    pub async fn start_thread(
        &self,
        checkout: CheckoutId,
        prompt: Prompt,
    ) -> Result<TurnHandle, RuntimeError> {
        let content = prompt.into_content();
        let turn = self
            .inner
            .db
            .run(move |db| {
                let thread = db.create_thread(checkout, None)?;
                let submitted = db.submit_prompt(
                    thread.id,
                    content,
                    model::default_model(),
                    thread.mutation_version,
                )?;
                Ok(submitted.turn())
            })
            .await?
            // Uma thread que acabou de nascer não tem turno aberto para o prompt entrar na fila.
            .ok_or(RuntimeError::Stopped)?
            .0;
        Ok(provider_turn::spawn(Arc::clone(&self.inner), turn))
    }
}
