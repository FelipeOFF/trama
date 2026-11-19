//! O runtime de uma instância: o banco, os providers e os turnos em execução.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use trama_acp::Agent;
use trama_core::{
    Availability, CheckoutId, Clock, LeaseOwnerId, ModelRef, ThreadId, Turn, WorkspaceId,
};
use trama_db::{Db, DbError, Opened, WorkspaceAvailability};
use trama_llm::Failure;

use crate::bridge::Bridge;
use crate::claude_agent::{self, ClaudeAgent};
use crate::model::{self, TurnModel};
use crate::options::LeaseTiming;
use crate::provider_turn::TurnSettings;
use crate::providers::Providers;
use crate::settings;
use crate::thread_title::{SentModel, Titles};
use crate::tools::ToolSet;
use crate::{
    ChosenModel, Instance, ModelSpec, Options, Prompt, RuntimeError, Settings, TurnHandle,
    acp_turn, provider_turn,
};

/// O motor de uma instância do Trama. Os clones dividem o mesmo banco.
#[derive(Debug, Clone)]
pub struct Runtime {
    pub(crate) inner: Arc<Inner>,
    /// Os pedidos de título em andamento (H19). Fora do [`Inner`], que eles levam junto.
    titles: Arc<Titles>,
}

/// A pasta do Trama na raiz do workspace, onde ficam as settings dele.
const WORKSPACE_DIR: &str = ".trama";

/// O que os turnos em execução dividem com o runtime.
#[derive(Debug)]
pub struct Inner {
    pub instance: Instance,
    pub db: Bridge,
    pub providers: Providers,
    pub claude_agent: ClaudeAgent,
    /// A pasta home das instruções pessoais e das chaves do CLI do `OpenCode`, se há uma.
    pub home: Option<PathBuf>,
    pub flush_interval: Duration,
    /// O dono das reservas dos turnos que este runtime executa (H10).
    pub owner: LeaseOwnerId,
    pub lease: LeaseTiming,
    /// O relógio do banco, que diz quando um turno em `waiting` volta.
    pub clock: Arc<dyn Clock>,
    pub resume_check: Duration,
    pub tools: Arc<ToolSet>,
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
        let claude_agent = ClaudeAgent::new(&instance, &options);
        let providers = Providers::new(
            &instance,
            options.env,
            options.keys,
            options.home.as_deref(),
        );
        Ok(Self {
            titles: Arc::default(),
            inner: Arc::new(Inner {
                instance,
                db,
                providers,
                claude_agent,
                home: options.home,
                flush_interval: options.flush_interval,
                owner: LeaseOwnerId::new(),
                lease: options.lease,
                clock: options.clock,
                resume_check: options.resume_check,
                tools: Arc::new(ToolSet::native()),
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
    /// [`Runtime::prompt_thread`] faz isto antes de mandar o prompt, para a thread não ficar presa
    /// num turno sem dono.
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
    /// catálogo do provider, como sem credencial, ou sem o Claude Agent, o turno termina `failed`
    /// com a falha.
    pub async fn start_thread(
        &self,
        checkout: CheckoutId,
        prompt: Prompt,
    ) -> Result<TurnHandle, RuntimeError> {
        let requested = prompt.model().cloned();
        let content = prompt.into_content();
        let place = self
            .inner
            .db
            .run(move |db| {
                let checkout = db.checkout(checkout)?;
                let root = db.workspace_root(checkout.workspace_id)?;
                Ok((checkout.root, root))
            })
            .await?;
        let (model, prepared) = self.prepare(place, None, requested).await?;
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
        self.sent(turn.thread_id, turn.model.clone(), Some(&prepared));
        Ok(self.spawn(turn, prepared))
    }

    /// Começa, em paralelo com o turno, o pedido que gera o título, o resumo, as keywords e os
    /// intents da thread que recebeu um envio no modelo `model` (H19). O pedido usa o modelo que
    /// o turno preparou, quando há um. A thread do Claude Agent recebe o título do próprio agente.
    fn sent(&self, thread: ThreadId, model: ModelRef, prepared: Option<&Prepared>) {
        if model.provider_id == claude_agent::PROVIDER {
            return;
        }
        let known = match prepared {
            Some(Prepared::Provider(Ok(ready), _)) => SentModel::Ready(ready.clone()),
            Some(Prepared::Provider(Err(_), _)) => SentModel::Unusable,
            Some(Prepared::Agent(_)) | None => SentModel::Unprepared,
        };
        self.titles
            .start(Arc::clone(&self.inner), thread, model, known);
    }

    /// Espera os pedidos de título das threads que receberam envios deste runtime (H19),
    /// inclusive os que começarem durante a espera. Um pedido que falha não grava nada e não
    /// muda o turno. Quando o último clone do runtime sai, os pedidos em andamento param.
    pub async fn wait_titles(&self) {
        self.titles.wait().await;
    }

    /// Escolhe o modelo do turno e o prepara: o provider com o modelo do catálogo, ou o Claude
    /// Agent de pé com o modelo entre os que ele oferece.
    async fn prepare(
        &self,
        (checkout_root, workspace_root): (PathBuf, Option<PathBuf>),
        thread_model: Option<ModelRef>,
        requested: Option<ModelSpec>,
    ) -> Result<(ModelRef, Prepared), RuntimeError> {
        let settings = self.inner.settings(workspace_root.as_deref())?;
        let chosen =
            model::choose(&self.inner.providers, &settings, thread_model, requested).await?;
        let prepared = if chosen.spec.provider == claude_agent::PROVIDER {
            Prepared::Agent(
                self.inner
                    .claude_agent
                    .prepare(&chosen.spec, &checkout_root)
                    .await?,
            )
        } else {
            let turn_settings = TurnSettings::read(&settings)?;
            Prepared::Provider(
                model::prepare(&self.inner.providers, &settings, &chosen.spec).await?,
                turn_settings,
            )
        };
        Ok((chosen.spec.model_ref(), prepared))
    }

    /// Executa o turno no provider ou no Claude Agent.
    fn spawn(&self, turn: Turn, prepared: Prepared) -> TurnHandle {
        let inner = Arc::clone(&self.inner);
        match prepared {
            Prepared::Provider(model, settings) => {
                provider_turn::spawn(inner, turn, model, settings)
            }
            Prepared::Agent(agent) => acp_turn::spawn(inner, turn, agent),
        }
    }

    /// Começa um turno com o prompt numa thread que já existe (H03), no modelo pedido no prompt,
    /// no do último turno da thread ou no das settings do workspace (H17). Na thread do Claude
    /// Agent, o turno vai à sessão dela, retomada se o runtime não a tem aberta (G07).
    ///
    /// Uma thread arquivada, com o checkout indisponível ou com turno aberto recusa o prompt antes
    /// de o modelo ser preparado; o turno aberto ([`RuntimeError::TurnOpen`]) não põe nada na
    /// fila. Um turno com a reserva vencida é encerrado antes da preparação (H10).
    pub async fn prompt_thread(
        &self,
        thread: ThreadId,
        prompt: Prompt,
    ) -> Result<TurnHandle, RuntimeError> {
        let requested = prompt.model().cloned();
        let content = prompt.into_content();
        let (refused, place) = self
            .inner
            .db
            .run(move |db| {
                db.close_expired_turn(thread)?;
                let record = db.thread(thread)?;
                let checkout = db.checkout(record.checkout_id)?;
                let root = db.workspace_root(record.workspace_id)?;
                Ok((refusal(db, thread)?, (checkout.root, root)))
            })
            .await?;
        if let Some(refused) = refused {
            return Err(refused);
        }
        let thread_model = self.inner.thread_model(thread).await?;
        let (model, prepared) = self.prepare(place, thread_model, requested).await?;
        // A recusa é lida de novo depois da `mutation_version`: um turno aberto por outro
        // processo entre as duas leituras muda a versão, e a escrita é refeita com a recusa nova.
        let submitted = self
            .inner
            .db
            .write(thread, move |db, version| {
                if let Some(refusal) = refusal(db, thread)? {
                    return Ok(Err(refusal));
                }
                db.submit_prompt(thread, content.clone(), model.clone(), version)
                    .map(Ok)
            })
            .await??;
        let turn = submitted.turn().ok_or(RuntimeError::Stopped)?.0;
        self.sent(thread, turn.model.clone(), Some(&prepared));
        Ok(self.spawn(turn, prepared))
    }
}

/// Por que a thread recusa o prompt agora, se recusa: arquivada, com o checkout indisponível ou
/// com um turno aberto, nesta ordem.
fn refusal(db: &Db, id: ThreadId) -> Result<Option<RuntimeError>, DbError> {
    let thread = db.thread(id)?;
    if thread.archived {
        return Ok(Some(RuntimeError::ThreadArchived { thread: id }));
    }
    if db.checkout_availability(thread.checkout_id)? == Availability::Unavailable {
        let root = db.checkout(thread.checkout_id)?.root;
        return Ok(Some(RuntimeError::CheckoutUnavailable { thread: id, root }));
    }
    Ok(db.open_turn(id)?.map(|turn| RuntimeError::TurnOpen {
        thread: id,
        turn: turn.id,
    }))
}

/// O que o turno precisa para começar, ou a falha com que ele termina.
enum Prepared {
    Provider(Result<TurnModel, Failure>, TurnSettings),
    Agent(Result<Agent, trama_acp::Failure>),
}
