//! O runtime de uma instância: o banco, os providers e os turnos em execução.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;
use trama_core::redaction::Source;
use trama_core::{
    Availability, Checkout, CheckoutId, Clock, ContentBlock, LeaseOwnerId, MessageId, ModelRef,
    QueuedMessage, ThreadId, Turn, TurnId, WorkspaceId, WorkspaceKind,
};
use trama_db::{
    Db, DbError, Edited, ModelChoice, ModelPreferences, NativePrompt, NativeResume, Opened,
    PendingDelivery, QueuePriority, SendNow, SendNowRequest, Submitted, WorkspaceAvailability,
};

use crate::TurnCancellation;
use crate::agents::Agents;
use crate::auxiliary::AuxiliaryRequests;
use crate::bridge::Bridge;
use crate::claude_agent;
use crate::environments;
use crate::file_index::FileIndexes;
use crate::hook_model::HookModel;
use crate::lease::Lease;
use crate::mcp::McpThreads;
use crate::model;
use crate::model_switch::{self, Switch};
use crate::options::{EnvVars, LeaseTiming};
use crate::owner::{self, Prepared};
use crate::prompt_submit;
use crate::provider_turn::TurnSettings;
use crate::providers::Providers;
use crate::redaction::DiskSources;
use crate::references;
use crate::secrets::Secrets;
use crate::session::Sessions;
use crate::settings::{self, LiveSettings};
use crate::skill_command::{self, Target};
use crate::thread_settings::{Barred, Checks};
use crate::thread_title::SentModel;
use crate::tools::ToolSet;
use crate::transcript::Transcripts;
use crate::turn_end;
use crate::{
    CancellationToken, ChosenModel, Instance, ModelSpec, Options, Prompt, RuntimeError, Sent,
    Settings, SettingsScope, TurnHandle,
};

/// O motor de uma instância do Trama. Os clones dividem o mesmo banco.
#[derive(Debug, Clone)]
pub struct Runtime {
    pub(crate) inner: Arc<Inner>,
    /// Os pedidos de título em andamento (H19). Fora do [`Inner`], que eles levam junto.
    titles: Arc<AuxiliaryRequests>,
    /// The turn summaries under way (#171), apart from the titles, which `trama run` waits for.
    pub(crate) summaries: Arc<AuxiliaryRequests>,
}

/// A pasta do Trama na raiz do workspace, onde ficam as settings dele.
pub const WORKSPACE_DIR: &str = ".trama";

/// O que os turnos em execução dividem com o runtime.
#[derive(Debug)]
pub struct Inner {
    pub instance: Instance,
    pub db: Bridge,
    pub providers: Providers,
    /// Os agentes conhecidos e os declarados nas settings, com as sessões das threads.
    pub agents: Agents,
    /// O estado do adaptador e do login de cada agente (#212).
    pub agent_states: crate::known_agents::AgentStates,
    /// A pasta home das instruções pessoais e das chaves do CLI do `OpenCode`, se há uma.
    pub home: Option<PathBuf>,
    /// A raiz de onde saem os arquivos de administrador do Claude Code (I60).
    pub system_root: PathBuf,
    pub flush_interval: Duration,
    /// O dono das reservas dos turnos que este runtime executa (H10).
    pub owner: LeaseOwnerId,
    pub lease: LeaseTiming,
    /// O relógio do banco, que diz quando um turno em `waiting` volta.
    pub clock: Arc<dyn Clock>,
    /// O fuso do dia local do registro de uso (J20).
    pub time_zone: jiff::tz::TimeZone,
    pub resume_check: Duration,
    pub tools: Arc<ToolSet>,
    /// A pasta temporária dos comandos do terminal.
    pub temp_dir: PathBuf,
    /// As settings dadas na hora, na frente das dos arquivos.
    pub settings: Vec<(String, Value)>,
    /// A última versão válida de cada arquivo de settings, que os turnos leem (H53).
    pub live: LiveSettings,
    /// As mudanças nas settings que um hook `ConfigChange` barrou neste processo, em cada thread
    /// (I69).
    pub barred: Barred,
    /// A conferência das settings de cada thread, uma de cada vez (I70).
    pub checks: Checks,
    /// Os servidores MCP de cada thread que o runtime executou.
    pub mcp: McpThreads,
    /// O motor dos hooks do processo.
    pub hooks: Arc<trama_hooks::Engine>,
    /// O cofre de segredos e o conjunto de redação que o banco aplica.
    pub secrets: Secrets,
    /// Os valores com nome que a redação lê do disco, como os `.env*` do checkout.
    pub disk_sources: Arc<DiskSources>,
    /// One redaction refresh at a time, so the live values only grow with the checkouts read
    /// (#161).
    pub redaction_refresh: tokio::sync::Mutex<()>,
    /// As variáveis do ambiente do processo, pelo seam de ambiente, para a redação (J16 d).
    pub env_vars: EnvVars,
    /// O que o JSONL de cada thread já tem (I20).
    pub transcripts: Transcripts,
    /// As threads que o processo começou a executar, as sessões dos hooks (I08).
    pub sessions: Sessions,
    /// O índice dos caminhos de cada checkout que os prompts do processo citaram (J30).
    pub files: FileIndexes,
    /// Serializes diff reads, including the drawer's automatic selection.
    pub(crate) diff_reads: Arc<tokio::sync::Mutex<()>>,
    /// As conexões do processo com os ambientes remotos e onde achar o que elas usam (J31).
    pub remotes: crate::environments::Remotes,
    /// O monitor do uso da máquina do processo (K26).
    pub machine: crate::machine::Machine,
    /// The instance event channel, for every subscriber (#136).
    pub events: crate::instance_events::InstanceEvents,
    /// Whether the runtime keeps the requests that wait for the person open for every view (#138).
    pub open_requests: bool,
    /// The requests open in this runtime, when it keeps them.
    pub requests: crate::open_requests::OpenRequests,
    /// The requests the open app shows too, for a runtime of its own (#138).
    pub published: Option<Arc<crate::ipc::Published>>,
    /// How many notifications a page of the Inbox brings.
    pub inbox_page: usize,
    /// The interactive terminals of the threads (#146), with the agent's background commands.
    pub terminals: Arc<crate::terminals::Terminals>,
    /// Whether the agent can run commands in the background (#175): only a runtime that outlives
    /// the turn, as the app's.
    pub background_terminals: bool,
    /// Where "Stop Subagent" reaches the agent turns of this process (#169).
    pub subagent_stops: crate::children::SubagentStops,
    /// The turns this runtime opened by itself for the agent's background commands (#175), for a
    /// view to follow.
    pub woken: crate::agent_terminals::WokenTurns,
    /// The native subagents this runtime started (#184), which `trama run` waits for.
    pub(crate) native_started: crate::subagents::Started,
    /// The native subagents waiting for a slot of the limits (#186, L104).
    pub(crate) subagent_queue: crate::subagent_queue::Queue,
    /// Which native subagents the runtime watches (#189).
    pub(crate) subagent_watch: crate::subagent_queue::Watch,
}

/// A [`Runtime`] that does not keep it open: its background tasks end with the last clone.
#[derive(Debug, Clone)]
pub struct WeakRuntime {
    inner: std::sync::Weak<Inner>,
    titles: std::sync::Weak<AuxiliaryRequests>,
    summaries: std::sync::Weak<AuxiliaryRequests>,
}

impl WeakRuntime {
    /// The runtime, while a clone of it is open.
    pub fn upgrade(&self) -> Option<Runtime> {
        Some(Runtime {
            inner: self.inner.upgrade()?,
            titles: self.titles.upgrade()?,
            summaries: self.summaries.upgrade()?,
        })
    }
}

/// O workspace aberto num diretório.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceOpened {
    /// O workspace, o checkout aberto, os repositórios e os avisos da abertura.
    pub opened: Opened,
    /// Se o diretório não pertencia a nenhum workspace e virou um workspace novo (H29).
    pub created: bool,
    /// O checkout da raiz do workspace virtual, quando o diretório é um membro dele: a thread
    /// nova trabalha nele, com o membro como principal (K35).
    pub virtual_root: Option<CheckoutId>,
    /// O que a pessoa precisa saber dos membros do workspace virtual, relidos na abertura.
    pub member_warnings: Vec<trama_db::MemberWarning>,
}

impl Inner {
    pub(crate) fn redactions(&self) -> trama_core::Redactions {
        crate::redaction::current().unwrap_or_else(|| self.secrets.redactions().clone())
    }

    /// O modelo do último turno da thread. Um turno importado de outro app guarda o modelo de lá
    /// (L126): a thread continua nele se um provider do Trama o tem, e senão sem modelo, para a
    /// escolha cair nas settings ou no padrão.
    pub async fn thread_model(&self, thread: ThreadId) -> Result<Option<ModelRef>, RuntimeError> {
        let context = self
            .db
            .run(move |db| db.thread_model_context(thread))
            .await?;
        match context.latest_model {
            Some(model) if context.latest_imported => {
                let settings = self.live_settings(context.workspace_root.as_deref())?;
                Ok(crate::imported_model::continuation(
                    &self.providers,
                    &settings,
                    model,
                    context.imported_acp_provider,
                )
                .await)
            }
            model => Ok(model),
        }
    }

    /// As settings da instância com as do workspace nesta raiz e, na frente delas, as dadas na
    /// hora.
    pub fn settings(&self, workspace_root: Option<&Path>) -> Result<Settings, RuntimeError> {
        Ok(self.given(Settings::load(self.settings_files(workspace_root))?))
    }

    /// As settings que valem no processo (H53): as da instância com as do workspace nesta raiz,
    /// cada arquivo na versão atual ou, quando ela não vale, na última versão válida, e as dadas na
    /// hora na frente delas.
    pub fn live_settings(&self, workspace_root: Option<&Path>) -> Result<Settings, RuntimeError> {
        let files = self.live.read(self.settings_files(workspace_root))?;
        Ok(self.given(files))
    }

    /// As settings dos arquivos com as dadas na hora na frente delas.
    pub fn given(&self, files: Settings) -> Settings {
        self.settings.iter().fold(files, |settings, (key, value)| {
            settings.with(key, value.clone())
        })
    }

    /// Os arquivos de settings, do que vale menos para o que vale mais: o da instância e o do
    /// workspace nesta raiz, cada um com o seu escopo.
    pub fn settings_files(&self, workspace_root: Option<&Path>) -> Vec<(SettingsScope, PathBuf)> {
        let instance = (SettingsScope::Instance, self.instance.settings());
        let workspace = workspace_root.map(|root| {
            let file = root.join(WORKSPACE_DIR).join(settings::FILE_NAME);
            (SettingsScope::Workspace, file)
        });
        std::iter::once(instance).chain(workspace).collect()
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
        let secrets = Secrets::new(instance.clone(), &options);
        let db = Bridge::open(
            instance.database(),
            Arc::clone(&options.clock),
            secrets.redactions().clone(),
        )
        .await?;
        let settings = instance.settings();
        db.run(move |db| {
            db.configure_new_thread_base(settings, crate::thread_diff::initial_diff_base);
            Ok(())
        })
        .await?;
        let agents = Agents::new(&instance, &options);
        let hooks = Arc::new(crate::hooks::engine(&options.env, options.home.as_deref()));
        let remotes =
            crate::environments::Remotes::new(options.remote_binaries, (options.env)("PATH"))
                .with_server(
                    options.environment_server,
                    (options.env)(crate::credentials::KEY_FILE_VAR),
                );
        let events = crate::instance_events::InstanceEvents::default();
        let providers = Providers::new(
            &instance,
            options.env,
            options.keys,
            options.home.as_deref(),
            events.clone(),
        )
        .with_local_servers(
            options.local_model_servers == crate::options::LocalModelServers::Probe,
        );
        let terminals = crate::terminals::Terminals::new(options.pty_host, events.clone());
        let published = options
            .requests_to_app
            .then(|| crate::ipc::Published::start(instance.clone()));
        let runtime = Self {
            titles: Arc::default(),
            summaries: Arc::default(),
            inner: Arc::new(Inner {
                instance,
                db,
                providers,
                agents,
                agent_states: crate::known_agents::AgentStates::default(),
                home: options.home,
                system_root: options.system_root,
                flush_interval: options.flush_interval,
                owner: LeaseOwnerId::new(),
                lease: options.lease,
                clock: options.clock,
                time_zone: options.time_zone,
                resume_check: options.resume_check,
                tools: Arc::new(ToolSet::native()),
                temp_dir: options.temp_dir,
                settings: options.settings,
                live: LiveSettings::default(),
                barred: Barred::default(),
                checks: Checks::default(),
                mcp: McpThreads::default(),
                hooks,
                secrets,
                disk_sources: Arc::default(),
                redaction_refresh: tokio::sync::Mutex::new(()),
                env_vars: options.env_vars,
                transcripts: Transcripts::default(),
                sessions: Sessions::default(),
                files: FileIndexes::new(options.file_index),
                diff_reads: Arc::default(),
                remotes,
                machine: crate::machine::Machine::new(options.machine_sampler),
                events,
                open_requests: options.open_requests,
                requests: crate::open_requests::OpenRequests::default(),
                published,
                inbox_page: options.inbox_page,
                terminals,
                background_terminals: options.background_terminals,
                subagent_stops: crate::children::SubagentStops::default(),
                woken: crate::agent_terminals::WokenTurns::default(),
                native_started: crate::subagents::Started::default(),
                subagent_queue: crate::subagent_queue::Queue::default(),
                subagent_watch: options.subagent_watch,
            }),
        };

        if runtime.inner.background_terminals {
            crate::agent_terminals::listen(&runtime);
        }
        if runtime.inner.subagent_watch == crate::subagent_queue::Watch::Instance {
            runtime.drive_subagents();
        }
        Ok(runtime)
    }

    /// A handle to this runtime that does not keep it open, for its own background tasks.
    pub(crate) fn downgrade(&self) -> WeakRuntime {
        WeakRuntime {
            inner: Arc::downgrade(&self.inner),
            titles: Arc::downgrade(&self.titles),
            summaries: Arc::downgrade(&self.summaries),
        }
    }

    /// O cofre de segredos da instância, com o conjunto de redação que o runtime aplica ao
    /// conteúdo da thread e que os avisos de hook usam.
    pub fn secrets(&self) -> &Secrets {
        &self.inner.secrets
    }

    /// The logins of the providers on this runtime's credentials and environment, as the app's
    /// onboarding signs in (#214), the same `trama auth login` keeps.
    pub fn logins(&self) -> crate::auth::Auth {
        crate::auth::Auth::on(
            self.inner.instance.clone(),
            self.inner.providers.credentials(),
            self.inner.providers.env(),
        )
    }

    /// A instância do runtime.
    pub fn instance(&self) -> &Instance {
        &self.inner.instance
    }

    /// The current time in the instance's local time zone.
    pub fn local_now(&self) -> jiff::Zoned {
        jiff::Timestamp::from_millisecond(self.inner.clock.now().as_millis())
            .unwrap_or_else(|_| jiff::Timestamp::now())
            .to_zoned(self.inner.time_zone.clone())
    }

    /// A new reader of the instance event channel (#136): it hears what this runtime does to the
    /// threads from now on, beside every other reader.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<crate::InstanceEvent> {
        self.inner.events.subscribe()
    }

    /// Every workspace of the instance, the one opened most recently first.
    pub async fn workspaces(&self) -> Result<Vec<trama_core::Workspace>, RuntimeError> {
        self.inner.db.run(|db| db.list_workspaces()).await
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
    /// O turno que a fila abre fica sem reserva e sem quem o execute. [`Runtime::prompt_thread`]
    /// encerra o turno vencido antes de mandar o prompt e assume o turno da fila, para a thread não
    /// ficar presa num turno sem dono. Um enviar agora pendente termina o turno como `cancelled`
    /// e mantém o substituto reservado para quem pediu o envio.
    ///
    /// O `StopFailure` do turno encerrado dispara aqui, no processo que o encerra.
    pub async fn close_expired_turn(&self, thread: ThreadId) -> Result<Option<Turn>, RuntimeError> {
        let closed = self
            .inner
            .db
            .run(move |db| db.close_expired_turn(thread))
            .await?;
        if let Some(turn) = &closed {
            turn_end::expired(&self.inner, turn, mpsc::unbounded_channel().0).await;
        }
        Ok(closed)
    }

    /// O workspace do diretório (H29): o do marcador do diretório ou o que o contém. Sem nenhum,
    /// o diretório vira um workspace novo, com o marcador gravado.
    pub async fn open_workspace(
        &self,
        dir: impl Into<PathBuf>,
    ) -> Result<WorkspaceOpened, RuntimeError> {
        let dir = dir.into();
        let again = dir.clone();
        let (opened, created, root) = self
            .inner
            .db
            .run(move |db| {
                let created = db.workspace_availability(&dir)? == WorkspaceAvailability::Create;
                let opened = db.open_workspace(&dir)?;
                let root = db.workspace_root(opened.workspace.id)?;
                Ok((opened, created, root))
            })
            .await?;
        if opened.workspace.kind != WorkspaceKind::Virtual {
            return Ok(WorkspaceOpened {
                opened,
                created,
                virtual_root: None,
                member_warnings: Vec::new(),
            });
        }
        let root = root.unwrap_or_else(|| opened.checkout.root.clone());
        let member_warnings =
            crate::virtual_workspace::sync(&self.inner, opened.workspace.id, &root).await?;
        self.inner
            .db
            .run(move |db| {
                let opened = db.open_workspace(&again)?;
                let virtual_root = crate::virtual_workspace::virtual_root(db, &opened)?;
                Ok(WorkspaceOpened {
                    opened,
                    created,
                    virtual_root,
                    member_warnings,
                })
            })
            .await
    }

    /// As settings do workspace: as da instância, sobrescritas chave por chave pelas do
    /// `.trama/settings.json` da raiz do workspace, com as dadas nas [`Options`] na frente das
    /// duas (H31).
    pub async fn settings(&self, workspace: WorkspaceId) -> Result<Settings, RuntimeError> {
        let root = self
            .inner
            .db
            .run(move |db| db.workspace_root(workspace))
            .await?;
        self.inner.settings(root.as_deref())
    }

    /// O modelo que um turno no workspace usaria (H17): o pedido, senão o do último turno da
    /// thread que não está no modelo padrão (L187), senão o das settings do workspace, senão o padrão do catálogo do primeiro provider
    /// com credencial (H51).
    pub async fn choose_model(
        &self,
        workspace: WorkspaceId,
        thread: Option<ThreadId>,
        requested: Option<ModelSpec>,
    ) -> Result<ChosenModel, RuntimeError> {
        let settings = self.settings(workspace).await?;
        let thread_model = match thread {
            Some(thread)
                if !self
                    .inner
                    .db
                    .run(move |db| db.model_follows_default(thread))
                    .await? =>
            {
                self.inner.thread_model(thread).await?
            }
            _ => None,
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
        self.start_thread_with_primary(checkout, None, prompt).await
    }

    /// Como [`Runtime::start_thread`], com o membro principal da thread na raiz de um workspace
    /// virtual (K34): a pasta inicial do terminal e do agente ACP, que fica fixa.
    pub async fn start_thread_with_primary(
        &self,
        checkout: CheckoutId,
        primary: Option<CheckoutId>,
        prompt: Prompt,
    ) -> Result<TurnHandle, RuntimeError> {
        let place = self
            .inner
            .db
            .run(move |db| {
                let checkout = db.checkout(checkout)?;
                if db.is_without_project(checkout.workspace_id)? {
                    return Err(DbError::PrivateThreadCheckout {
                        checkout: checkout.id.to_string(),
                    });
                }
                let root = db.workspace_root(checkout.workspace_id)?;
                Ok((checkout.root, root))
            })
            .await?;
        let redactions = refresh_redaction(&self.inner, checkout).await?;
        crate::redaction::CURRENT
            .scope(
                redactions,
                Box::pin(self.start_in_checkout(checkout, primary, prompt, place)),
            )
            .await
    }

    async fn start_in_checkout(
        &self,
        checkout: CheckoutId,
        primary: Option<CheckoutId>,
        prompt: Prompt,
        place: (PathBuf, Option<PathBuf>),
    ) -> Result<TurnHandle, RuntimeError> {
        let requested = prompt.model().cloned();
        let mode = prompt.checkout();
        let content = prompt.into_content();
        // A thread nova ainda não tem título: o nome da cópia sai do começo do prompt (K16),
        // redigido com os segredos do checkout já lidos, para um valor do `.env` não virar nome de
        // branch nem de pasta.
        let named = self
            .inner
            .redactions()
            .text(&crate::turn_end::text(&content))
            .into_owned();
        let (attached, servers) = Box::pin(references::attached(
            &self.inner,
            None,
            checkout,
            &place,
            content,
        ))
        .await?;
        let checked = Box::pin(self.preflight(checkout, &place.0, &attached.environments)).await?;
        // A thread born without a model asked stays on the default model (L189).
        let on_default = requested.is_none();
        let effort = requested.as_ref().and_then(|spec| spec.effort);
        let (model, prepared) = self
            .prepare_with_preferences(place.clone(), &ModelPreferences::default(), None, requested)
            .await?;
        let thread = ThreadId::new();
        let events = mpsc::unbounded_channel();
        notify(&events.0, &checked);
        let provider = matches!(prepared, Prepared::Provider(..));
        let target = Target { thread, checkout };
        let hook_model = self.hook_model(thread, &place, &model, Some(&prepared));
        let cited = attached.environments.clone();
        let expanded = self
            .incoming(target, &place, provider, attached, &events.0, &hook_model)
            .await?;
        let content = expanded.content;
        let choice = if on_default {
            model.into()
        } else {
            asked_model(model, &prepared, effort)
        };
        let workspace_root = place.1.clone();
        let instance = Arc::clone(&self.inner);
        let turn = self
            .inner
            .db
            .run(move |db| {
                let automatic =
                    crate::compaction::automatic_default(&instance, workspace_root.as_deref());
                let thread =
                    db.create_thread_in(thread, checkout, primary, None, (automatic, on_default))?;
                instance.events.send(crate::InstanceEvent::ThreadCreated {
                    thread: thread.id,
                    workspace: thread.workspace_id,
                });
                let submitted = db.submit_prompt_with_drafts(
                    thread.id,
                    content,
                    choice,
                    thread.mutation_version,
                    None,
                    None,
                )?;
                let turn = submitted.turn();
                if let Some((turn, _)) = &turn {
                    environments::record(db, turn.id, &cited, &checked.divergences)?;
                }
                Ok(turn)
            })
            .await?
            // Uma thread que acabou de nascer não tem turno aberto para o prompt entrar na fila.
            .ok_or(RuntimeError::Stopped)?
            .0;
        expanded
            .invocation
            .record(&self.inner, turn.thread_id)
            .await?;
        // A cópia nasce com a thread, antes de o turno começar a rodar nela (K14).
        self.start_isolation(
            turn.thread_id,
            (checkout, place.1.as_deref()),
            &named,
            mode,
            &events.0,
        )
        .await?;
        if let Some(servers) = servers {
            self.inner.mcp.adopt(turn.thread_id, servers);
        }
        self.sent(turn.thread_id, turn.model.clone(), Some(&prepared));
        Ok(self.spawn_with(turn, prepared, events))
    }

    /// Cria a cópia de uma thread nova que nasce isolada (K14), antes de o turno começar a rodar
    /// nela, com o nome tirado de `named`, o começo do prompt. Um ambiente remoto citado não muda
    /// nada: as tools dele rodam nele, sem isolamento, e o bloco `<isolated-checkout>` diz isso ao
    /// agente.
    async fn start_isolation(
        &self,
        thread: ThreadId,
        (checkout, workspace_root): (CheckoutId, Option<&Path>),
        named: &str,
        mode: Option<crate::CheckoutMode>,
        events: &mpsc::UnboundedSender<crate::TurnEvent>,
    ) -> Result<(), RuntimeError> {
        if self.checkout_mode(workspace_root, mode)? == crate::CheckoutMode::Isolated {
            crate::isolation::create(&self.inner, thread, Some(named), checkout, events).await?;
        }
        Ok(())
    }

    /// The name of the copy of an empty thread of a project (#156), from the start of its first
    /// prompt, redacted as a new thread's (K16); `None` for a thread that already has its place.
    fn first_name(&self, found: &Found, content: &[ContentBlock]) -> Option<String> {
        found.first.then(|| {
            self.inner
                .redactions()
                .text(&crate::turn_end::text(content))
                .into_owned()
        })
    }

    /// Gives the empty thread of a project its isolated checkout with its first turn (#156), as
    /// a new thread's: as the prompt asks, or as `workspace.new_thread_checkout` says.
    async fn first_isolation(
        &self,
        turn: &Turn,
        (checkout, workspace_root): (CheckoutId, Option<&Path>),
        named: Option<&str>,
        mode: Option<crate::CheckoutMode>,
        events: &mpsc::UnboundedSender<crate::TurnEvent>,
    ) -> Result<(), RuntimeError> {
        let Some(named) = named.filter(|_| turn.index == 0) else {
            return Ok(());
        };
        let isolated = async {
            if self.checkout_mode(workspace_root, mode)? == crate::CheckoutMode::Isolated {
                let _lease = Lease::hold(&self.inner, turn.id, CancellationToken::new()).await?;
                Box::pin(crate::isolation::create_for_first_turn(
                    &self.inner,
                    (turn.thread_id, turn.id),
                    named,
                    checkout,
                    events,
                ))
                .await?;
            }
            Ok(())
        }
        .await;
        match isolated {
            Err(
                error @ RuntimeError::Db(
                    DbError::TurnClosed { .. }
                    | DbError::TurnLeased { .. }
                    | DbError::LeaseLost { .. },
                ),
            ) => Err(error),
            Err(error) => {
                let notice = crate::isolation::not_isolated_notice(error);
                let _ = events.send(crate::TurnEvent::IsolationNotice { notice });
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// O modo de checkout de uma thread nova no checkout: o pedido no prompt ou o da setting
    /// `workspace.new_thread_checkout` do workspace.
    fn checkout_mode(
        &self,
        workspace_root: Option<&Path>,
        requested: Option<crate::CheckoutMode>,
    ) -> Result<crate::CheckoutMode, RuntimeError> {
        if let Some(mode) = requested {
            return Ok(mode);
        }
        let settings = self.inner.live_settings(workspace_root)?;
        Ok(settings
            .get(crate::NEW_THREAD_CHECKOUT_SETTING)?
            .unwrap_or_default())
    }

    /// O modelo do prompt a uma thread que já existe: o do turno aberto, que lê a fila sem preparar
    /// nada, ou o que este runtime escolhe e prepara (H17), depois do `PreModelSwitch` de um modelo
    /// pedido, com os avisos dele.
    async fn prompt_model(
        &self,
        found: &Found,
        thread: ThreadId,
        requested: Option<ModelSpec>,
        events: &mpsc::UnboundedSender<crate::TurnEvent>,
    ) -> Result<PromptModel, RuntimeError> {
        if let Some(open) = &found.open {
            return Ok((open.model.clone().into(), None, Vec::new()));
        }
        let thread_model = self.inner.thread_model(thread).await?;
        let switch = self
            .switching(
                thread,
                &found.place,
                thread_model.as_ref(),
                requested,
                events,
            )
            .await?;
        let (model, prepared) = self
            .prepare_on_thread(thread, found.place.clone(), thread_model, switch.requested)
            .await?;
        Ok((model, Some(prepared), switch.notices))
    }

    /// Dispara o `PreModelSwitch` do prompt que pede o modelo `requested` à thread no modelo
    /// `from`, com os avisos em `events`.
    async fn switching(
        &self,
        thread: ThreadId,
        (root, workspace_root): &(PathBuf, Option<PathBuf>),
        from: Option<&ModelRef>,
        requested: Option<ModelSpec>,
        events: &mpsc::UnboundedSender<crate::TurnEvent>,
    ) -> Result<Switch, RuntimeError> {
        let place = (root.clone(), workspace_root.as_deref());
        model_switch::requested(&self.inner, thread, place, from, requested, events.clone()).await
    }

    /// O prompt que a thread vai receber depois dos hooks do envio: o `UserPromptSubmit`, com o
    /// prompt como a pessoa o escreveu, e a expansão do `/nome` do começo dele (I11, I24). O
    /// `model` responde aos hooks `prompt` dos dois.
    async fn incoming(
        &self,
        target: Target,
        place: &(PathBuf, Option<PathBuf>),
        provider: bool,
        prompt: references::Attached,
        events: &mpsc::UnboundedSender<crate::TurnEvent>,
        model: &HookModel,
    ) -> Result<skill_command::Expanded, RuntimeError> {
        let content = if provider {
            let place = (place.0.clone(), place.1.as_deref());
            prompt_submit::submit(
                &self.inner,
                target.thread,
                place,
                prompt,
                events.clone(),
                model,
            )
            .await?
        } else {
            prompt.content
        };
        let mut expanded =
            skill_command::expand(&self.inner, target, provider, content, events, model).await?;
        // The texts attached to the prompt are kept among the thread's files, and the model reads
        // them on demand by their URI (L46).
        let instance = self.inner.instance.clone();
        let redactions = self.inner.redactions();
        let content = std::mem::take(&mut expanded.content);
        expanded.content = tokio::task::spawn_blocking(move || {
            let mut content = content;
            crate::attachments::keep(&instance, target.thread, &mut content, &redactions);
            content
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?;
        Ok(expanded)
    }

    /// O modelo que responde aos hooks `prompt` do envio à thread no modelo `model` (I16): o que o
    /// envio preparou, ou o da thread, preparado só se um hook pedir.
    fn hook_model(
        &self,
        thread: ThreadId,
        place: &(PathBuf, Option<PathBuf>),
        model: &ModelRef,
        prepared: Option<&Prepared>,
    ) -> HookModel {
        HookModel::new(
            Arc::clone(&self.inner),
            place.1.clone(),
            thread,
            model.clone(),
            sent_model(prepared).unwrap_or(SentModel::Unprepared),
        )
    }

    /// Dispara o `StopFailure` do turno de reserva vencida que a procura da thread encerrou.
    async fn recovered(&self, found: &Found, events: &mpsc::UnboundedSender<crate::TurnEvent>) {
        if let Some(turn) = &found.recovered {
            turn_end::expired(&self.inner, turn, events.clone()).await;
            // A native child's turn owes its parent the report, and its prompts left wait for a
            // slot (#189).
            self.report_recovered(turn.clone());
        }
    }

    /// Se o prompt vai a um turno de provider, e não de agente externo: o que o runtime preparou,
    /// ou, sem nada preparado, o turno aberto que lê a fila.
    fn on_provider(
        &self,
        found: &Found,
        prepared: Option<&Prepared>,
    ) -> Result<bool, RuntimeError> {
        if let Some(prepared) = prepared {
            return Ok(matches!(prepared, Prepared::Provider(..)));
        }
        let Some(open) = &found.open else {
            return Ok(true);
        };
        let settings = self.inner.live_settings(found.place.1.as_deref())?;
        Ok(!crate::agents::external(
            &settings,
            &open.model.provider_id,
        )?)
    }

    /// Começa, em paralelo com o turno, o pedido que gera o título, o resumo, as keywords e os
    /// intents da thread que recebeu um envio no modelo `model` (H19). O pedido usa o modelo que
    /// o turno preparou, quando há um. A thread de um agente externo, o Claude Agent ou um
    /// declarado nas settings, recebe o título do próprio agente.
    fn sent(&self, thread: ThreadId, model: ModelRef, prepared: Option<&Prepared>) {
        if model.provider_id == claude_agent::PROVIDER {
            return;
        }
        let Some(known) = sent_model(prepared) else {
            return;
        };
        self.titles
            .start(Arc::clone(&self.inner), thread, model, known);
    }

    /// Espera os pedidos de título das threads que receberam envios deste runtime (H19),
    /// inclusive os que começarem durante a espera. Um pedido que falha não grava nada e não
    /// muda o turno. Quando o último clone do runtime sai, os pedidos em andamento param.
    pub async fn wait_titles(&self) {
        self.titles.wait(None).await;
    }

    /// Asks the model for a new title of the thread now ("Regenerate Title", #143), with the
    /// model of its last turn, and keeps it with the summary, keywords and intents; returns the
    /// title. A thread with no turn yet, or one whose agent gives its title, is refused with
    /// [`RuntimeError::TitleNotGenerated`].
    pub async fn regenerate_thread_title(&self, thread: ThreadId) -> Result<String, RuntimeError> {
        crate::thread_title::regenerate(&self.inner, thread).await
    }

    pub(crate) async fn wait_title(&self, thread: ThreadId) {
        self.titles.wait(Some(thread)).await;
    }

    /// Prepares the model of a prompt to the thread, as [`Runtime::prepare`]: a thread on the
    /// default model (L187) leaves the model of its last turn out of the choice and runs on the
    /// default with the effort remembered for the resolved model (L190). A prompt that asks for a model takes the
    /// thread off the default only in the write that accepts the prompt (L189): the choice says so.
    async fn prepare_on_thread(
        &self,
        thread: ThreadId,
        place: (PathBuf, Option<PathBuf>),
        thread_model: Option<ModelRef>,
        requested: Option<ModelSpec>,
    ) -> Result<(ModelChoice, Prepared), RuntimeError> {
        let preferences = self
            .inner
            .db
            .run(move |db| db.model_preferences(thread))
            .await?;
        let asked = requested.is_some();
        let effort = requested.as_ref().and_then(|spec| spec.effort);
        let (model, prepared) = self
            .prepare_with_preferences(place, &preferences, thread_model, requested)
            .await?;
        let choice = if asked {
            asked_model(model, &prepared, effort)
        } else {
            model.into()
        };
        Ok((choice, prepared))
    }

    /// Resolves the model first (H17, L189), then the effort for that model (L190).
    async fn prepare_with_preferences(
        &self,
        (checkout_root, workspace_root): (PathBuf, Option<PathBuf>),
        preferences: &ModelPreferences,
        mut thread_model: Option<ModelRef>,
        requested: Option<ModelSpec>,
    ) -> Result<(ModelRef, Prepared), RuntimeError> {
        let settings = self.inner.live_settings(workspace_root.as_deref())?;
        if preferences.follows {
            thread_model = None;
        }
        let explicit_effort = requested.as_ref().is_some_and(|spec| spec.effort.is_some());
        let chosen =
            model::choose(&self.inner.providers, &settings, thread_model, requested).await?;
        let preference = if explicit_effort {
            model::EffortPreference::default()
        } else {
            let configured = settings.get(model::MODEL_SETTING).ok().flatten();
            model::EffortPreference::for_model(preferences, &chosen.spec, configured.as_ref())
        };
        self.prepare_chosen(&checkout_root, &settings, chosen, preference)
            .await
    }

    /// Escolhe o modelo do turno e o prepara: o provider com o modelo do catálogo, ou o agente
    /// externo, o Claude Agent ou um declarado nas settings, de pé com o modelo entre os que ele
    /// oferece.
    async fn prepare(
        &self,
        (checkout_root, workspace_root): (PathBuf, Option<PathBuf>),
        thread_model: Option<ModelRef>,
        requested: Option<ModelSpec>,
    ) -> Result<(ModelRef, Prepared), RuntimeError> {
        let settings = self.inner.live_settings(workspace_root.as_deref())?;
        let chosen =
            model::choose(&self.inner.providers, &settings, thread_model, requested).await?;
        self.prepare_chosen(
            &checkout_root,
            &settings,
            chosen,
            model::EffortPreference::default(),
        )
        .await
    }

    /// Prepares the chosen model: the external agent that offers it, or the provider's model,
    /// with the remembered effort when the provider's model takes that level.
    async fn prepare_chosen(
        &self,
        checkout_root: &Path,
        settings: &settings::Settings,
        mut chosen: model::ChosenModel,
        preference: model::EffortPreference,
    ) -> Result<(ModelRef, Prepared), RuntimeError> {
        let agent = self
            .inner
            .agents
            .prepare(&chosen.spec, checkout_root, settings)
            .await?;
        let prepared = if let Some(agent) = agent {
            Prepared::Agent(agent)
        } else {
            let turn_settings = TurnSettings::read(settings)?;
            let mut ready = model::prepare(
                &self.inner.providers,
                settings,
                &chosen.spec,
                chosen.listed.clone(),
            )
            .await?;
            if let Ok(model) = &mut ready {
                model.effort = preference.resolve(chosen.spec.effort, &model.model.efforts);
                chosen.spec.effort = model.effort;
            }
            Prepared::Provider(Box::new(ready), turn_settings)
        };
        Ok((chosen.spec.model_ref(), prepared))
    }

    /// Executa o turno no provider ou no Claude Agent numa task própria, com os turnos que a fila
    /// abrir depois dele.
    pub(crate) fn spawn(&self, turn: Turn, prepared: Prepared) -> TurnHandle {
        self.spawn_with(turn, prepared, mpsc::unbounded_channel())
    }

    /// Como [`Runtime::spawn`], com os eventos neste canal, que já pode trazer os avisos dos hooks
    /// do prompt.
    fn spawn_with(
        &self,
        turn: Turn,
        prepared: Prepared,
        (events, receiver): Channel,
    ) -> TurnHandle {
        let cancel = TurnCancellation::new(turn.id);
        let (thread, id) = (turn.thread_id, turn.id);
        self.inner.terminals.turn_started(thread, id);
        let task = tokio::spawn(owner::run(
            self.clone(),
            turn,
            prepared,
            cancel.clone(),
            events,
        ));
        let receiver = crate::open_requests::between(&self.inner, thread, id, receiver);
        TurnHandle::new(thread, id, receiver, cancel, task)
    }

    /// Manda o prompt a uma thread que já existe (H03, H08). Sem turno aberto, o prompt abre um
    /// turno no modelo pedido no prompt, no do último turno da thread ou no das settings do
    /// workspace (H17), e este runtime o executa; na thread do Claude Agent, o turno vai à sessão
    /// dela, retomada se o runtime não a tem aberta (G07).
    ///
    /// Com um turno aberto, deste runtime ou de outro processo, o prompt entra na fila da thread
    /// sem preparar modelo nenhum (D15): quem executa o turno aberto a lê. O modelo pedido não
    /// vale para a mensagem na fila; o turno que a lê usa o modelo dele.
    ///
    /// Um turno com a reserva vencida é encerrado antes (H10). Se a fila dele abre o turno
    /// seguinte, este runtime o assume: o prompt entra na fila desse turno, que o lê quando
    /// começa, e o handle devolvido o executa. Uma thread arquivada ou com o checkout indisponível
    /// recusa o prompt.
    pub async fn prompt_thread(
        &self,
        thread: ThreadId,
        prompt: Prompt,
    ) -> Result<Sent, RuntimeError> {
        Box::pin(async {
            let prepared = self.prepare_existing(thread, prompt, None).await?;
            let submitted = self.submit_prepared(&prepared, None).await?;
            let delivers_drafts = prepared.delivery.is_some();
            self.finish_prepared(prepared, submitted)
                .await
                .map_err(|error| after_submission(error, delivers_drafts))
        })
        .await
    }

    pub(crate) async fn prepare_existing(
        &self,
        thread: ThreadId,
        prompt: Prompt,
        native_model: Option<(ModelRef, Prepared)>,
    ) -> Result<PreparedPrompt, RuntimeError> {
        let found = if native_model.is_some() {
            self.find(thread, true).await?
        } else {
            self.find_for_user_prompt(thread, true).await?
        };
        let redactions = refresh_redaction(&self.inner, found.checkout).await?;
        crate::redaction::CURRENT
            .scope(
                redactions.clone(),
                Box::pin(self.prepare_in_checkout(thread, prompt, found, native_model, redactions)),
            )
            .await
    }

    async fn prepare_in_checkout(
        &self,
        thread: ThreadId,
        prompt: Prompt,
        found: Found,
        native_model: Option<(ModelRef, Prepared)>,
        redactions: trama_core::Redactions,
    ) -> Result<PreparedPrompt, RuntimeError> {
        let requested = prompt.model().cloned();
        let mode = prompt.checkout();
        let delivery = prompt.pending_delivery.clone();
        let content = prompt.into_content();
        let named = self.first_name(&found, &content);
        let events = mpsc::unbounded_channel();
        self.recovered(&found, &events.0).await;
        let (attached, _) = Box::pin(references::attached(
            &self.inner,
            Some(thread),
            found.checkout,
            &found.place,
            content,
        ))
        .await?;
        let checked =
            Box::pin(self.preflight(found.checkout, &found.place.0, &attached.environments))
                .await?;
        notify(&events.0, &checked);
        let (model, prepared, switched) = if let Some((model, prepared)) = native_model {
            (model.into(), Some(prepared), Vec::new())
        } else {
            self.prompt_model(&found, thread, requested, &events.0)
                .await?
        };
        let provider = self.on_provider(&found, prepared.as_ref())?;
        let target = Target {
            thread,
            checkout: found.checkout,
        };
        let hook_model = self.hook_model(thread, &found.place, &model.model, prepared.as_ref());
        let cited = attached.environments.clone();
        let expanded = self
            .incoming(
                target,
                &found.place,
                provider,
                attached,
                &events.0,
                &hook_model,
            )
            .await?;
        let content = with_notices(expanded.content, switched);
        Ok(PreparedPrompt {
            thread,
            found,
            events,
            content,
            model,
            prepared,
            cited,
            divergences: checked.divergences,
            invocation: expanded.invocation,
            named,
            mode,
            redactions,
            delivery,
        })
    }

    pub(crate) async fn submit_prepared(
        &self,
        prompt: &PreparedPrompt,
        priority: Option<QueuePriority>,
    ) -> Result<Submitted, RuntimeError> {
        crate::redaction::CURRENT
            .scope(
                prompt.redactions.clone(),
                self.submit(
                    prompt.thread,
                    prompt.content.clone(),
                    prompt.model.clone(),
                    (prompt.cited.clone(), prompt.divergences.clone()),
                    (prompt.found.first, priority, prompt.found.place.1.clone()),
                    (None, prompt.delivery.clone()),
                ),
            )
            .await
    }

    pub(crate) async fn finish_prepared(
        &self,
        prompt: PreparedPrompt,
        submitted: Submitted,
    ) -> Result<Sent, RuntimeError> {
        crate::redaction::CURRENT
            .scope(
                prompt.redactions.clone(),
                self.finish_in_checkout(prompt, submitted),
            )
            .await
    }

    async fn finish_in_checkout(
        &self,
        prompt: PreparedPrompt,
        submitted: Submitted,
    ) -> Result<Sent, RuntimeError> {
        let PreparedPrompt {
            thread,
            found,
            events,
            model,
            prepared,
            invocation,
            mut named,
            mode,
            ..
        } = prompt;
        invocation.record(&self.inner, thread).await?;
        let mut turn = match (submitted, found.adopted) {
            (Submitted::Started { turn, .. }, _) => *turn,
            (Submitted::Queued(_), Some(adopted)) => {
                // Only the turn this prompt opens is the thread's first.
                named = None;
                adopted
            }
            (Submitted::Queued(queued), None) => {
                // A mensagem na fila também é um envio. O modelo só está pronto quando o turno
                // aberto apareceu enquanto este runtime preparava o seu.
                self.sent(thread, model.model, prepared.as_ref());
                return Ok(Sent::Queued(queued));
            }
        };
        self.first_isolation(
            &turn,
            (found.checkout, found.place.1.as_deref()),
            named.as_deref(),
            mode,
            &events.0,
        )
        .await?;
        let prepared = self.ready(&mut turn, prepared, found.place).await?;
        self.sent(thread, turn.model.clone(), Some(&prepared));
        Ok(Sent::Started(self.spawn_with(turn, prepared, events)))
    }

    /// Opens a turn in the thread with the content, the notices of the agent's background
    /// commands that ended while the thread was idle (#175, L86), as the reference wakes the
    /// thread. The content goes as it is: no references, prompt hooks or title request, as no
    /// person wrote it. With a turn open meanwhile, it waits in the queue for that turn to read.
    pub(crate) async fn wake_thread(
        &self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
    ) -> Result<(), RuntimeError> {
        self.wake(thread, content, WakeReason::Background).await
    }

    pub(crate) async fn wake_with_agent_message(
        &self,
        sender: ThreadId,
        recipient: ThreadId,
        content: Vec<ContentBlock>,
    ) -> Result<(), RuntimeError> {
        let runtime = self.clone();
        // Once accepted, delivery and starting the recipient must survive a cancelled sender.
        tokio::spawn(async move {
            runtime
                .wake(recipient, content, WakeReason::Agent(sender))
                .await
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?
    }

    pub(crate) async fn wake_with_native_report(
        &self,
        parent: ThreadId,
        child_turn: TurnId,
        content: Vec<ContentBlock>,
    ) -> Result<(), RuntimeError> {
        if let Err(error) = self
            .wake(parent, content.clone(), WakeReason::Report(child_turn))
            .await
        {
            if matches!(error, RuntimeError::ImportedReadOnly { .. }) {
                return Err(error);
            }
            self.inner
                .db
                .write(parent, move |db, version| {
                    db.submit_native_report((parent, child_turn), content.clone(), None, version)
                })
                .await?;
            tracing::warn!(%parent, %child_turn, %error, "queued the subthread report without waking the parent");
        }
        Ok(())
    }

    async fn wake(
        &self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
        reason: WakeReason,
    ) -> Result<(), RuntimeError> {
        let found = self.find(thread, true).await?;
        let redactions = refresh_redaction(&self.inner, found.checkout).await?;
        crate::redaction::CURRENT
            .scope(
                redactions,
                Box::pin(self.wake_in_checkout(thread, content, found, reason)),
            )
            .await
    }

    async fn wake_in_checkout(
        &self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
        found: Found,
        reason: WakeReason,
    ) -> Result<(), RuntimeError> {
        let events = mpsc::unbounded_channel();
        self.recovered(&found, &events.0).await;
        let (model, prepared, switched) =
            self.prompt_model(&found, thread, None, &events.0).await?;
        let content = with_notices(content, switched);
        let submitted = if let WakeReason::Report(child_turn) = reason {
            let submitted = self
                .submit_waking_report(
                    (thread, child_turn),
                    content,
                    model.model,
                    found.place.1.as_deref(),
                )
                .await?;
            let Some(submitted) = submitted else {
                return Ok(());
            };
            submitted
        } else {
            self.submit(
                thread,
                content,
                model,
                (Vec::new(), Vec::new()),
                (false, None, found.place.1.clone()),
                (
                    match reason {
                        WakeReason::Agent(sender) => Some(sender),
                        _ => None,
                    },
                    None,
                ),
            )
            .await?
        };
        let mut turn = match (submitted, found.adopted) {
            (Submitted::Started { turn, .. }, _) => *turn,
            (Submitted::Queued(_), Some(adopted)) => adopted,
            (Submitted::Queued(_), None) => return Ok(()),
        };
        match self.ready(&mut turn, prepared, found.place).await {
            Ok(prepared) => self.inner.woken.start(thread, || {
                if !matches!(reason, WakeReason::Background) {
                    self.inner.native_started.add_wake(thread, turn.id);
                }
                self.spawn_with(turn, prepared, events)
            }),
            Err(error) => {
                tracing::warn!(%thread, %error, "could not run the turn from an agent notification");
            }
        }
        Ok(())
    }

    async fn submit_waking_report(
        &self,
        (thread, child_turn): (ThreadId, TurnId),
        content: Vec<ContentBlock>,
        model: ModelRef,
        root: Option<&Path>,
    ) -> Result<Option<Submitted>, RuntimeError> {
        let inner = Arc::clone(&self.inner);
        let settings_root = root.map(Path::to_path_buf);
        let delivered = self
            .inner
            .db
            .write(thread, move |db, version| {
                let limits = match native_limits(db, &inner, thread, settings_root.as_deref())? {
                    Ok(limits) => limits,
                    Err(error) => return Ok(Err(error)),
                };
                let grandparent = limits.map(|(parent, _)| parent);
                let report = db.submit_native_report_in_limits(
                    (thread, child_turn),
                    content.clone(),
                    Some((&model, inner.owner)),
                    version,
                    limits,
                )?;
                Ok(Ok(report.map(|(submitted, deferred)| {
                    (submitted, grandparent.filter(|_| deferred))
                })))
            })
            .await??;
        let Some((submitted, deferred)) = delivered else {
            return Ok(None);
        };
        if deferred.is_some() {
            self.drive_subagents();
        }
        Ok(Some(submitted))
    }

    /// The model of the turn a prompt opened, prepared already, or of the turn it adopted.
    async fn ready(
        &self,
        turn: &mut Turn,
        prepared: Option<Prepared>,
        place: (PathBuf, Option<PathBuf>),
    ) -> Result<Prepared, RuntimeError> {
        // Sem o modelo pronto, o turno é o que este runtime assumiu, ou o que o prompt abriu porque
        // o turno aberto terminou entre a leitura e o envio.
        match prepared {
            Some(prepared) => Ok(prepared),
            None => self.prepare_adopted(turn, place).await,
        }
    }

    /// Envia agora (D16): cancela o turno aberto da thread, mantendo o parcial, e abre
    /// um turno novo com as mensagens da fila seguidas do prompt, que este runtime executa. Sem
    /// turno aberto, o prompt abre o turno do mesmo jeito.
    ///
    /// O pedido é persistido, e o executor anterior encerra o stream e as tools antes de fechar
    /// o turno. O fechamento abre o substituto com a fila seguida do prompt e o reserva para este
    /// runtime. Se a reserva anterior vencer, a transferência usa o parcial já gravado.
    ///
    /// O modelo é o pedido no prompt, o do último turno da thread ou o das settings (H17). Uma
    /// thread arquivada ou com o checkout indisponível recusa o prompt.
    ///
    /// In a native child, the turn waits in the queue for a slot of the limits when it would
    /// need one that is not free, or while the child's first task waits (L119, L122):
    /// [`Sent::Queued`] says so, and the card and the sidebar show "Queued".
    pub async fn send_now(&self, thread: ThreadId, prompt: Prompt) -> Result<Sent, RuntimeError> {
        let found = self.find_for_user_prompt(thread, false).await?;
        let redactions = refresh_redaction(&self.inner, found.checkout).await?;
        crate::redaction::CURRENT
            .scope(
                redactions,
                Box::pin(self.send_now_in_checkout(thread, prompt, found)),
            )
            .await
    }

    async fn send_now_in_checkout(
        &self,
        thread: ThreadId,
        prompt: Prompt,
        found: Found,
    ) -> Result<Sent, RuntimeError> {
        let requested = prompt.model().cloned();
        let mode = prompt.checkout();
        let delivery = prompt.pending_delivery.clone();
        let content = prompt.into_content();
        let named = self.first_name(&found, &content);
        let (attached, _) = Box::pin(references::attached(
            &self.inner,
            Some(thread),
            found.checkout,
            &found.place,
            content,
        ))
        .await?;
        let checked =
            Box::pin(self.preflight(found.checkout, &found.place.0, &attached.environments))
                .await?;
        let thread_model = self.inner.thread_model(thread).await?;
        let events = mpsc::unbounded_channel();
        notify(&events.0, &checked);
        let switch = self
            .switching(
                thread,
                &found.place,
                thread_model.as_ref(),
                requested,
                &events.0,
            )
            .await?;
        let (model, prepared) = self
            .prepare_on_thread(thread, found.place.clone(), thread_model, switch.requested)
            .await?;
        let provider = matches!(prepared, Prepared::Provider(..));
        let target = Target {
            thread,
            checkout: found.checkout,
        };
        let hook_model = self.hook_model(thread, &found.place, &model.model, Some(&prepared));
        let cited = attached.environments.clone();
        let expanded = self
            .incoming(
                target,
                &found.place,
                provider,
                attached,
                &events.0,
                &hook_model,
            )
            .await?;
        let request = Arc::new(SendNowRequest {
            turn: TurnId::new(),
            owner: self.inner.owner,
            model: model.model.clone(),
            content: with_notices(expanded.content, switch.notices),
            environments: Some(environments::prompt_environments(
                &cited,
                &checked.divergences,
            )),
            skill: expanded.invocation.into_skill(),
        });
        let request_id = request.turn;
        let delivers_drafts = delivery.is_some();
        let sent = self
            .await_send_now(thread, request, found.place.1.clone(), (delivery, model))
            .await?;
        let turn = match sent {
            SendNow::Started(turn) => *turn,
            // The child waits for a slot (L119, L122): its turn opens from the queue.
            SendNow::Queued(queued) => {
                let sent = self.left_for_slot(thread, queued);
                self.deliver_queued_send_report(request_id).await;
                return Ok(sent);
            }
        };
        self.first_isolation(
            &turn,
            (found.checkout, found.place.1.as_deref()),
            named.as_deref(),
            mode,
            &events.0,
        )
        .await
        .map_err(|error| after_submission(error, delivers_drafts))?;
        self.sent(thread, turn.model.clone(), Some(&prepared));
        Ok(Sent::Started(self.spawn_with(turn, prepared, events)))
    }

    /// Asks for the "Send now" until the turn under way ends and its replacement opens, or waits
    /// in the queue for a slot (L119, L122).
    async fn await_send_now(
        &self,
        thread: ThreadId,
        request: Arc<SendNowRequest>,
        root: Option<PathBuf>,
        (delivery, choice): (Option<PendingDelivery>, ModelChoice),
    ) -> Result<SendNow, RuntimeError> {
        loop {
            let request = Arc::clone(&request);
            let inner = Arc::clone(&self.inner);
            let root = root.clone();
            let delivery = delivery.clone();
            let choice = choice.clone();
            let ready = self
                .inner
                .db
                .write(thread, move |db, version| {
                    let limits = match native_limits(db, &inner, thread, root.as_deref())? {
                        Ok(limits) => limits.map(|(_, limits)| limits),
                        Err(error) => return Ok(Err(error)),
                    };
                    match db.request_send_now_with_drafts(
                        thread,
                        &request,
                        version,
                        limits,
                        (delivery.as_ref(), Some(&choice)),
                    ) {
                        Err(error @ DbError::TurnClosed { .. }) if delivery.is_some() => {
                            Ok(Err(after_submission(error.into(), true)))
                        }
                        other => Ok(Ok(other?)),
                    }
                })
                .await??;
            if let Some(sent) = ready {
                return Ok(sent);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Wakes the scheduler for a prompt that waits in a native child's queue (L119, L122).
    fn left_for_slot(&self, thread: ThreadId, queued: QueuedMessage) -> Sent {
        self.inner
            .events
            .send(crate::InstanceEvent::ThreadChanged { thread });
        self.drive_subagents();
        Sent::Queued(queued)
    }

    async fn deliver_queued_send_report(&self, request: TurnId) {
        match self
            .inner
            .db
            .run(move |db| db.report_for_queued_send(request))
            .await
        {
            Ok(Some(turn)) => self.deliver_finished_subagent(turn).await,
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "the cancelled subthread report could not be read");
            }
        }
    }

    /// Edits the person's message `message`, a prompt that opened a turn of the thread (L17): the
    /// message and everything after it make way for a turn with the edited prompt, which this
    /// runtime runs, as the reference's "Sending this edit will remove later messages…".
    ///
    /// The prompt goes through the same steps as one sent to the thread, with the model of the
    /// thread or the one it asks for. The removal and the new turn are one write, so a refusal
    /// leaves the thread as it was: a thread with an open turn refuses with
    /// [`DbError::EditWhileRunning`] (the app stops the turn first), a message that did not open a
    /// turn of the person with [`DbError::MessageNotEditable`], and a message that is gone with
    /// [`DbError::NotFound`]. The external agent's session, which saw the removed messages, gives
    /// way to a new one. In a native child with no free slot, the edited turn waits in the queue
    /// for one (L122), and [`Sent::Queued`] says so.
    pub async fn edit_message(
        &self,
        thread: ThreadId,
        message: MessageId,
        prompt: Prompt,
    ) -> Result<Sent, RuntimeError> {
        let found = self.find(thread, false).await?;
        if found.open.is_some() {
            return Err(DbError::EditWhileRunning {
                thread: thread.to_string(),
            }
            .into());
        }
        let redactions = refresh_redaction(&self.inner, found.checkout).await?;
        crate::redaction::CURRENT
            .scope(
                redactions,
                Box::pin(self.edit_in_checkout(thread, message, prompt, found)),
            )
            .await
    }

    async fn edit_in_checkout(
        &self,
        thread: ThreadId,
        message: MessageId,
        prompt: Prompt,
        found: Found,
    ) -> Result<Sent, RuntimeError> {
        let requested = prompt.model().cloned();
        let content = prompt.into_content();
        let events = mpsc::unbounded_channel();
        let (attached, _) = Box::pin(references::attached(
            &self.inner,
            Some(thread),
            found.checkout,
            &found.place,
            content,
        ))
        .await?;
        let checked =
            Box::pin(self.preflight(found.checkout, &found.place.0, &attached.environments))
                .await?;
        notify(&events.0, &checked);
        let thread_model = self.inner.thread_model(thread).await?;
        let switch = self
            .switching(
                thread,
                &found.place,
                thread_model.as_ref(),
                requested,
                &events.0,
            )
            .await?;
        let (model, prepared) = self
            .prepare_on_thread(thread, found.place.clone(), thread_model, switch.requested)
            .await?;
        let provider = matches!(prepared, Prepared::Provider(..));
        let target = Target {
            thread,
            checkout: found.checkout,
        };
        let hook_model = self.hook_model(thread, &found.place, &model.model, Some(&prepared));
        let cited = attached.environments.clone();
        let expanded = self
            .incoming(
                target,
                &found.place,
                provider,
                attached,
                &events.0,
                &hook_model,
            )
            .await?;
        let content = with_notices(expanded.content, switch.notices);
        let edited = model.clone();
        let environments = environments::prompt_environments(&cited, &checked.divergences);
        let skill = expanded.invocation.into_skill();
        let inner = Arc::clone(&self.inner);
        let root = found.place.1.clone();
        let outcome = self
            .inner
            .db
            .write(thread, move |db, version| {
                let limits = match native_limits(db, &inner, thread, root.as_deref())? {
                    Ok(limits) => limits.map(|(_, limits)| (limits, inner.owner)),
                    Err(error) => return Ok(Err(error)),
                };
                Ok(Ok(db.edit_message_in_limits(
                    thread,
                    message,
                    content.clone(),
                    edited.clone(),
                    version,
                    (limits, Some(&environments), skill.as_ref()),
                )?))
            })
            .await??;
        self.inner.agents.forget_session(thread);
        let turn = match outcome {
            Edited::Started(started) => started.0,
            // The child waits for a slot for the edited turn (L122).
            Edited::Queued(queued) => {
                return Ok(self.left_for_slot(thread, queued));
            }
        };
        self.inner
            .events
            .send(crate::InstanceEvent::ThreadChanged { thread });
        self.sent(thread, turn.model.clone(), Some(&prepared));
        Ok(Sent::Started(self.spawn_with(turn, prepared, events)))
    }

    /// Finds the working checkout for a new prompt from the person.
    async fn find_for_user_prompt(
        &self,
        thread: ThreadId,
        close_expired: bool,
    ) -> Result<Found, RuntimeError> {
        match self.find(thread, close_expired).await {
            Err(RuntimeError::NotIsolated { .. }) => {
                self.isolate_imported_child(thread).await?;
                self.find(thread, close_expired).await
            }
            found => found,
        }
    }

    /// A thread que vai receber um prompt: recusa a thread arquivada ou com o checkout
    /// indisponível e acha o turno aberto.
    ///
    /// Com `close_expired`, encerra antes o turno com a reserva vencida (H10), e este runtime
    /// assume o turno que a fila dele abrir: o processo que o executava parou, e alguém precisa
    /// executar a fila.
    async fn find(&self, thread: ThreadId, close_expired: bool) -> Result<Found, RuntimeError> {
        let owner = self.inner.owner;
        let (refused, found) = self
            .inner
            .db
            .run(move |db| {
                let recovered = if close_expired {
                    db.close_expired_turn_for(thread, owner)?
                } else {
                    None
                };
                let took_over = match &recovered {
                    Some(turn) => !db.turn_cancel_requested(turn.id)?,
                    None => false,
                };
                let (checkout, root, first) = place_of(db, thread)?;
                let open = db.open_turn(thread)?;
                let adopted = match &open {
                    Some(turn) if took_over => db
                        .turn_lease(turn.id)?
                        .is_some_and(|lease| lease.owner == owner)
                        .then(|| turn.clone()),
                    _ => None,
                };
                let found = Found {
                    checkout: checkout.id,
                    first,
                    place: (checkout.root, root),
                    open,
                    adopted,
                    recovered,
                };
                Ok((refusal(db, thread)?, found))
            })
            .await?;
        refused.map_or(Ok(found), Err)
    }

    /// Envia o prompt à thread: abre um turno com ele, ou o põe na fila de um turno aberto.
    ///
    /// A recusa é lida de novo depois da `mutation_version`: uma mudança de outro processo entre
    /// as duas leituras muda a versão, e a escrita é refeita com a recusa nova.
    ///
    /// O turno que o prompt abre grava os ambientes que ele cita, com as divergências da
    /// conferência; um prompt na fila não muda os ambientes do turno aberto e os guarda para o
    /// turno que a fila abrir com ele.
    async fn submit(
        &self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
        model: ModelChoice,
        (cited, divergences): (Vec<environments::TurnEnvironment>, Vec<String>),
        (first, priority, settings_root): (bool, Option<QueuePriority>, Option<PathBuf>),
        (sender, delivery): (Option<ThreadId>, Option<PendingDelivery>),
    ) -> Result<Submitted, RuntimeError> {
        let inner = Arc::clone(&self.inner);
        let input = PromptWrite {
            thread,
            content,
            model,
            first,
            sender,
            root: settings_root.clone(),
            delivery,
        };
        let (submitted, deferred) = self
            .inner
            .db
            .write(thread, move |db, version| {
                if let Some(refusal) = refusal(db, thread)? {
                    return Ok(Err(refusal));
                }
                let result = if let Some(priority) = priority {
                    input
                        .delegated(db, &inner, version, priority)?
                        .map(|submitted| (submitted, None))
                } else {
                    input.interactive(db, &inner, version)?
                };
                let (submitted, deferred) = match result {
                    Ok(result) => result,
                    Err(error) => return Ok(Err(error)),
                };
                if let Err(error) =
                    environments::record_submission(db, &submitted, &cited, &divergences)
                {
                    if input.delivery.is_some() {
                        return Ok(Err(after_submission(error.into(), true)));
                    }
                    return Err(error);
                }
                Ok(Ok((submitted, deferred)))
            })
            .await??;
        if deferred.is_some() {
            self.drive_subagents();
        }
        Ok(submitted)
    }

    /// Opens the turn of the prompts waiting in a native child's queue, in a slot of the limits,
    /// and runs it here; `None` when nothing waits any more. A start that opened the turn and
    /// could not run it says which turn it opened.
    pub(crate) async fn resume_subagent_turn(
        &self,
        child: ThreadId,
        parent: ThreadId,
        previous: Option<TurnId>,
        priority: QueuePriority,
    ) -> Result<Option<TurnHandle>, (RuntimeError, Option<TurnId>)> {
        let found = self
            .find(child, false)
            .await
            .map_err(|error| (error, None))?;
        let inner = Arc::clone(&self.inner);
        let root = found.place.1.clone();
        let resumed = self
            .inner
            .db
            .write(child, move |db, version| {
                let limits = match native_limits(db, &inner, child, root.as_deref())? {
                    Ok(Some((_, limits))) => limits,
                    Ok(None) => return Ok(Ok(NativeResume::Taken)),
                    Err(error) => return Ok(Err(error)),
                };
                Ok(Ok(db.resume_queued_subagent_in_order(
                    (child, parent),
                    previous,
                    (version, inner.owner),
                    (limits, Some(priority)),
                )?))
            })
            .await
            .and_then(|resumed| resumed)
            .map_err(|error| (error, None))?;
        match resumed {
            NativeResume::Started(mut turn) => {
                let prepared = self
                    .prepare_adopted(&mut turn, found.place)
                    .await
                    .map_err(|error| (error, Some(turn.id)))?;
                Ok(Some(self.spawn(*turn, prepared)))
            }
            NativeResume::Full => Err((RuntimeError::SubagentSlotsFull, None)),
            NativeResume::Taken => Ok(None),
        }
    }

    /// The model of a native child's first task that another process queued, prepared here.
    pub(crate) async fn prepare_model(
        &self,
        thread: ThreadId,
        model: ModelRef,
    ) -> Result<(ModelRef, Prepared), RuntimeError> {
        let found = self.find(thread, false).await?;
        self.prepare(found.place, Some(model), None).await
    }

    /// Prepara o modelo de um turno assumido com a reserva segurada: a preparação pode levar mais
    /// que o prazo que o turno tem ao ser assumido ou aberto aqui, e sem a reserva renovada outro
    /// processo o encerraria antes de ele começar (H10).
    async fn prepare_adopted(
        &self,
        turn: &mut Turn,
        place: (PathBuf, Option<PathBuf>),
    ) -> Result<Prepared, RuntimeError> {
        if let Some(prepared) = self.prepare_queued_model(turn).await? {
            return Ok(prepared);
        }
        let _lease = Lease::hold(&self.inner, turn.id, CancellationToken::new()).await?;
        Ok(self.prepare(place, Some(turn.model.clone()), None).await?.1)
    }

    /// Prepares a queue successor when its predecessor has no prepared model to reuse.
    pub(crate) async fn prepare_queued_successor(
        &self,
        turn: &mut Turn,
    ) -> Result<Prepared, RuntimeError> {
        let thread = turn.thread_id;
        let (checkout, root, _) = self.inner.db.run(move |db| place_of(db, thread)).await?;
        self.prepare_adopted(turn, (checkout.root, root)).await
    }

    /// A fila reserva o sucessor com o modelo anterior. Resolve Default e atualiza a escolha se
    /// a thread mudou o esforço desse modelo (L190), enquanto o turno ainda está pendente.
    pub(crate) async fn prepare_queued_model(
        &self,
        turn: &mut Turn,
    ) -> Result<Option<Prepared>, RuntimeError> {
        let (thread, id, owner) = (turn.thread_id, turn.id, self.inner.owner);
        let inherited = turn.model.clone();
        let queued = self
            .inner
            .db
            .run(move |db| {
                let preferences = db.model_preferences(thread)?;
                let changed = preferences
                    .for_model(&inherited.provider_id, &inherited.model_id)
                    .is_some_and(|saved| saved.effort != inherited.effort);
                if !preferences.follows && !changed {
                    return Ok(None);
                }
                let (checkout, root, _) = place_of(db, thread)?;
                Ok(Some(((checkout.root, root), preferences, inherited)))
            })
            .await?;
        let Some((place, preferences, inherited)) = queued else {
            return Ok(None);
        };
        let _lease = Lease::hold(&self.inner, id, CancellationToken::new()).await?;
        let (model, prepared) = match self
            .prepare_with_preferences(place, &preferences, Some(inherited), None)
            .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                let category = if error.is_usage() {
                    trama_core::FailureCategory::InvalidRequest
                } else {
                    trama_core::FailureCategory::Internal
                };
                return Ok(Some(Prepared::Unavailable(trama_llm::Failure::new(
                    category,
                    None,
                    error.to_string(),
                ))));
            }
        };
        if model != turn.model {
            let resolved = model.clone();
            self.inner
                .db
                .write(thread, move |db, version| {
                    db.set_pending_turn_model((thread, id), owner, version, &resolved)
                })
                .await?;
            turn.model = model;
        }
        Ok(Some(prepared))
    }
}

const fn asked_model(
    model: ModelRef,
    prepared: &Prepared,
    effort: Option<trama_core::Effort>,
) -> ModelChoice {
    let choice = ModelChoice::asked(model);
    if matches!(prepared, Prepared::Provider(..)) {
        choice.with_requested_effort(effort)
    } else {
        choice
    }
}

#[derive(Clone, Copy)]
enum WakeReason {
    Background,
    Agent(ThreadId),
    Report(TurnId),
}

type InteractiveSubmission = Result<(Submitted, Option<ThreadId>), RuntimeError>;

fn after_submission(error: RuntimeError, delivered_drafts: bool) -> RuntimeError {
    if delivered_drafts {
        RuntimeError::PromptRecorded(Box::new(error))
    } else {
        error
    }
}

struct PromptWrite {
    thread: ThreadId,
    content: Vec<ContentBlock>,
    /// The model, and whether the prompt asked for it, which takes the thread off the default in
    /// the write that opens the turn (L189).
    model: ModelChoice,
    first: bool,
    sender: Option<ThreadId>,
    root: Option<PathBuf>,
    delivery: Option<PendingDelivery>,
}

impl PromptWrite {
    fn delegated(
        &self,
        db: &mut Db,
        inner: &Inner,
        version: trama_core::MutationVersion,
        priority: QueuePriority,
    ) -> Result<Result<Submitted, RuntimeError>, DbError> {
        let limits = match native_limits(db, inner, self.thread, self.root.as_deref())? {
            Ok(Some((_, limits))) => limits,
            Ok(None) => return Ok(Err(RuntimeError::SubagentTaskTaken)),
            Err(error) => return Ok(Err(error)),
        };
        let task = db.submit_native_task_in_order(
            self.thread,
            self.content.clone(),
            &self.model.model,
            (version, inner.owner),
            (limits, Some(priority)),
        )?;
        Ok(match task {
            trama_db::NativeTask::Submitted(submitted) => Ok(submitted),
            trama_db::NativeTask::Taken => Err(RuntimeError::SubagentTaskTaken),
            trama_db::NativeTask::Full => Err(RuntimeError::SubagentSlotsFull),
        })
    }

    fn interactive(
        &self,
        db: &mut Db,
        inner: &Inner,
        version: trama_core::MutationVersion,
    ) -> Result<InteractiveSubmission, DbError> {
        let (parent, limits) = match native_limits(db, inner, self.thread, self.root.as_deref())? {
            Ok(Some(found)) => found,
            Ok(None) => {
                let submitted = db.submit_prompt_with_drafts(
                    self.thread,
                    self.content.clone(),
                    self.model.clone(),
                    version,
                    self.first.then_some(inner.owner),
                    self.delivery.as_ref(),
                )?;
                return Ok(Ok((submitted, None)));
            }
            Err(error) => return Ok(Err(error)),
        };
        let prompt = db.submit_subagent_prompt_with_drafts(
            (self.thread, parent),
            self.content.clone(),
            self.model.clone(),
            (version, inner.owner),
            (limits, self.sender),
            self.delivery.as_ref(),
        )?;
        let result = match prompt {
            NativePrompt::Submitted(submitted) => (submitted, None),
            NativePrompt::Deferred(prompt) => (Submitted::Queued(prompt), Some(parent)),
        };
        Ok(Ok(result))
    }
}

/// O modelo do prompt a uma thread que já existe, o que o runtime preparou para ele e os avisos do
/// `PreModelSwitch`.
type PromptModel = (ModelChoice, Option<Prepared>, Vec<ContentBlock>);

/// O que o envio sabe do modelo que preparou, para os pedidos auxiliares (H19, I16); `None` no
/// agente externo, que dá o título e roda os hooks dele.
fn sent_model(prepared: Option<&Prepared>) -> Option<SentModel> {
    match prepared {
        Some(Prepared::Agent(_)) => None,
        Some(Prepared::Unavailable(_)) => Some(SentModel::Unusable),
        Some(Prepared::Provider(model, _)) => Some(match model.as_ref() {
            Ok(ready) => SentModel::Ready(ready.clone()),
            Err(_) => SentModel::Unusable,
        }),
        // Sem o modelo pronto, o pedido confere nas settings se a thread é de um agente.
        None => Some(SentModel::Unprepared),
    }
}

/// O prompt com os avisos dos hooks no fim, gravados com ele.
fn with_notices(mut content: Vec<ContentBlock>, notices: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content.extend(notices);
    content
}

/// O canal dos eventos de um turno: quem manda e quem lê.
type Channel = (
    mpsc::UnboundedSender<crate::TurnEvent>,
    mpsc::UnboundedReceiver<crate::TurnEvent>,
);

/// A thread que vai receber um prompt: onde ela trabalha, o turno aberto dela e, se este runtime
/// acabou de assumi-lo, o turno que a fila de um processo que parou abriu, e o turno de reserva
/// vencida que este runtime encerrou.
#[derive(Debug)]
struct Found {
    /// O checkout da thread.
    checkout: CheckoutId,
    /// Whether it is an empty thread of a project whose first turn picks its checkout (#156).
    first: bool,
    place: (PathBuf, Option<PathBuf>),
    open: Option<Turn>,
    adopted: Option<Turn>,
    recovered: Option<Turn>,
}

/// A prompt with preflight and hooks complete, ready to submit once a slot is available.
#[derive(Debug)]
pub struct PreparedPrompt {
    thread: ThreadId,
    found: Found,
    events: Channel,
    content: Vec<ContentBlock>,
    model: ModelChoice,
    prepared: Option<Prepared>,
    cited: Vec<environments::TurnEnvironment>,
    divergences: Vec<String>,
    invocation: skill_command::Invocation,
    named: Option<String>,
    mode: Option<crate::CheckoutMode>,
    redactions: trama_core::Redactions,
    delivery: Option<PendingDelivery>,
}

/// Where the thread works: its checkout, the root of its workspace and whether its first turn
/// picks the checkout, as an empty thread of a project's (#156).
fn place_of(db: &Db, thread: ThreadId) -> Result<(Checkout, Option<PathBuf>, bool), DbError> {
    let record = db.thread(thread)?;
    let checkout = db.checkout(record.checkout_id)?;
    let root = db.workspace_root(record.workspace_id)?;
    Ok((checkout, root, db.awaits_first_turn(thread)?))
}

/// Por que a thread recusa o prompt agora, se recusa: arquivada ou com o checkout indisponível,
/// nesta ordem.
fn refusal(db: &Db, id: ThreadId) -> Result<Option<RuntimeError>, DbError> {
    let thread = db.thread(id)?;
    if let Some(reason) = db.imported_read_only(id)? {
        return Ok(Some(RuntimeError::ImportedReadOnly { thread: id, reason }));
    }
    if thread.archived {
        return Ok(Some(RuntimeError::ThreadArchived { thread: id }));
    }
    if db.native_child(id)?.is_some_and(|child| !child.shared)
        && !db.isolation(id)?.is_some_and(|copy| copy.is_live())
    {
        return Ok(Some(RuntimeError::NotIsolated { thread: id }));
    }
    if db.checkout_availability(thread.checkout_id)? == Availability::Unavailable {
        let root = db.checkout(thread.checkout_id)?.root;
        return Ok(Some(RuntimeError::CheckoutUnavailable { thread: id, root }));
    }
    Ok(None)
}

/// The parent of a native child and the limits its turns take a slot within (L104), read from
/// the live settings in the write that takes the slot; `None` for any other thread. Every write
/// that opens or queues a native child's turn reads them here.
fn native_limits(
    db: &Db,
    inner: &Inner,
    thread: ThreadId,
    root: Option<&Path>,
) -> Result<Result<Option<(ThreadId, trama_db::SubagentLimits)>, RuntimeError>, DbError> {
    let Some(child) = db.native_child(thread)? else {
        return Ok(Ok(None));
    };
    Ok(inner
        .subagent_limits(root)
        .map(|limits| Some((child.parent, limits))))
}

/// The redaction of one checkout's turns and prompts (#161): the rules of its checkout, and the
/// values of the runtime's live set, which this refresh brings up to date with the files of the
/// checkout and every checkout the process read before. A turn of another checkout that runs at
/// the same time keeps its own rules and sees the new values, so a secret of one checkout never
/// reaches the model through the turn of the other.
pub async fn refresh_redaction(
    inner: &Inner,
    checkout: CheckoutId,
) -> Result<trama_core::Redactions, RuntimeError> {
    refresh_redaction_for(inner, Some(checkout)).await
}

pub async fn refresh_redaction_for(
    inner: &Inner,
    checkout: Option<CheckoutId>,
) -> Result<trama_core::Redactions, RuntimeError> {
    if let Err(error) = inner.secrets.refresh().await {
        tracing::warn!(%error, "the secret vault could not be read for redaction");
    }
    let live = inner.secrets.redactions();
    let (dirs, workspace_root) = match checkout {
        Some(checkout) => inner.db.run(move |db| checkout_place(db, checkout)).await?,
        None => (Vec::new(), None),
    };
    let rules = crate::redaction::rules(&inner.live_settings(workspace_root.as_deref())?)?;
    let sources = Arc::clone(&inner.disk_sources);
    let read_checkout = rules.covers(Source::Checkout);
    let home = inner
        .home
        .clone()
        .filter(|_| rules.covers(Source::CredentialFiles));
    let read_providers = inner.providers.credential_values();
    // The values read last are written last: a refresh that read fewer checkouts does not undo
    // one that read more.
    let _refreshing = inner.redaction_refresh.lock().await;
    let (checkout_values, credentials, provider) = tokio::task::spawn_blocking(move || {
        let checkout = if read_checkout {
            sources.checkout(&dirs)
        } else {
            Vec::new()
        };
        let credentials = home.map_or_else(Vec::new, |home| sources.credentials(&home));
        (checkout, credentials, read_providers())
    })
    .await
    .map_err(|_| RuntimeError::Stopped)?;
    let process = if rules.covers(Source::Process) {
        crate::redaction::secret_vars(inner.env_vars.list())
    } else {
        Vec::new()
    };
    live.replace_source(Source::Provider, provider);
    live.update_scoped_checkout_files(checkout_values);
    let redactions = live.scoped();
    redactions.replace_source(Source::Process, process);
    redactions.replace_source_files(Source::CredentialFiles, credentials);
    redactions.set_rules(rules);
    Ok(redactions)
}

/// As pastas do checkout cujos arquivos a redação lê, a raiz e a de cada repositório que uma
/// thread nele enxerga, e a raiz do workspace.
fn checkout_place(
    db: &Db,
    checkout: CheckoutId,
) -> Result<(Vec<PathBuf>, Option<PathBuf>), DbError> {
    let record = db.checkout(checkout)?;
    let scope = db.checkout_scope(checkout)?;
    let mut dirs = vec![scope.root.clone()];
    for listed in &scope.repositories {
        if Some(listed.repository.id) != record.repository_id {
            dirs.push(listed.dir.clone());
        }
    }
    // Os `.env` de cada membro do workspace virtual valem na thread da raiz dele.
    dirs.extend(scope.members.iter().map(|member| member.root.clone()));
    dirs.sort();
    dirs.dedup();
    Ok((dirs, db.workspace_root(record.workspace_id)?))
}

/// Os avisos da conferência dos ambientes do turno, como eventos dele.
fn notify(
    events: &mpsc::UnboundedSender<crate::TurnEvent>,
    checked: &crate::environments::Preflight,
) {
    for notice in checked.notices() {
        let _ = events.send(crate::TurnEvent::EnvironmentNotice {
            notice: notice.clone(),
        });
    }
}
