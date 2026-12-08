//! O que muda de um runtime para outro: o relógio, o ambiente, a pasta home, a chave das
//! credenciais, o ritmo das gravações e da reserva dos turnos, o ambiente do Claude Agent, a pasta
//! temporária do terminal e as settings dadas na hora.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use serde_json::Value;
use trama_core::{Clock, SystemClock};
use trama_fuzzy::PathIndex;
use trama_llm::credentials::{CipherKey, KeyError, KeySource};

use crate::credentials;
use crate::file_index::BuildIndex;
use crate::machine_sampler::{FileSampler, MACHINE_SAMPLE_FILE_VAR, MachineSampler, SystemSampler};

/// Lê uma variável de ambiente.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Lista as variáveis de ambiente, cada uma como `(nome, valor)`.
#[derive(Clone)]
pub struct EnvVars(Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>);

impl EnvVars {
    fn new(list: impl Fn() -> Vec<(String, String)> + Send + Sync + 'static) -> Self {
        Self(Arc::new(list))
    }

    /// As variáveis agora.
    pub fn list(&self) -> Vec<(String, String)> {
        (self.0)()
    }
}

impl fmt::Debug for EnvVars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores podem ser segredos: nada aparece.
        f.debug_struct("EnvVars").finish_non_exhaustive()
    }
}

/// Quanto o parcial da resposta espera entre uma gravação e outra (H20).
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

/// De quanto em quanto tempo o turno em `waiting` confere o relógio (D17).
const RESUME_CHECK: Duration = Duration::from_secs(1);

/// O prazo da reserva de um turno e de quanto em quanto tempo o dono a renova (H10).
const LEASE: LeaseTiming = LeaseTiming {
    ttl: Duration::from_secs(30),
    renew_every: Duration::from_secs(10),
};

/// O prazo da reserva de um turno e de quanto em quanto tempo o runtime a renova.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaseTiming {
    pub ttl: Duration,
    pub renew_every: Duration,
}

/// As opções de um [`crate::Runtime`].
///
/// O padrão usa o relógio do sistema, as variáveis de ambiente, a pasta home e a pasta temporária do
/// processo, a chave
/// das credenciais no keychain (ou no arquivo de [`crate::KEY_FILE_VAR`]), grava o parcial a cada
/// 250 ms e reserva cada turno por 30 s, renovando a reserva a cada 10 s, e confere o horário de
/// volta de um turno em `waiting` a cada segundo. O Claude Agent usa o ambiente do login shell.
#[derive(Clone)]
pub struct Options {
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) env: EnvLookup,
    pub(crate) env_vars: EnvVars,
    pub(crate) home: Option<PathBuf>,
    pub(crate) keys: SharedKeys,
    pub(crate) flush_interval: Duration,
    pub(crate) lease: LeaseTiming,
    pub(crate) resume_check: Duration,
    /// O ambiente do Claude Agent no lugar do login shell.
    pub(crate) agent_environment: Option<BTreeMap<OsString, OsString>>,
    /// O registry do ACP e o prefixo das releases dos adaptadores no lugar dos públicos (#212).
    pub(crate) agent_registry: Option<(String, String)>,
    /// A pasta temporária dos comandos do terminal.
    pub(crate) temp_dir: PathBuf,
    /// A raiz de onde saem os arquivos de administrador do Claude Code.
    pub(crate) system_root: PathBuf,
    /// As settings dadas na hora, como as flags do CLI, na ordem em que foram dadas.
    pub(crate) settings: Vec<(String, Value)>,
    /// O fuso do dia local do registro de uso (J20).
    pub(crate) time_zone: TimeZone,
    /// Monta o índice dos caminhos de um checkout (J30).
    pub(crate) file_index: BuildIndex,
    /// A pasta com os binários do `trama-remote` de cada plataforma (J10); sem ela, a do
    /// executável do processo.
    pub(crate) remote_binaries: Option<PathBuf>,
    /// O executável que serve o `trama-env` aos agentes ACP (J37); sem ele, o do processo.
    pub(crate) environment_server: Option<PathBuf>,
    /// Mede a máquina para o monitor (K26); sem troca, a máquina real.
    pub(crate) machine_sampler: Arc<dyn MachineSampler>,
    /// Whether the requests that wait for the person stay open for every view (#138).
    pub(crate) open_requests: bool,
    /// Whether the requests that wait for the person show in the open app too (#138).
    pub(crate) requests_to_app: bool,
    /// How many notifications a page of the Inbox brings (#152, L58).
    pub(crate) inbox_page: usize,
    /// The pty of the interactive terminals (#146, L13).
    pub(crate) pty_host: Arc<dyn crate::PtyHost>,
    /// Whether the agent can run commands in the background (#175).
    pub(crate) background_terminals: bool,
    /// Which native subagents the runtime watches (#189).
    pub(crate) subagent_watch: crate::subagent_queue::Watch,
    /// Whether the runtime looks for the local model servers, Ollama and LM Studio (#213).
    pub(crate) local_model_servers: LocalModelServers,
}

/// Whether the runtime looks for the local model servers (#213).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalModelServers {
    Probe,
    Skip,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock),
            env: Arc::new(|name| std::env::var(name).ok()),
            env_vars: EnvVars::new(process_vars),
            home: std::env::home_dir(),
            keys: credentials::process_keys(),
            flush_interval: FLUSH_INTERVAL,
            lease: LEASE,
            resume_check: RESUME_CHECK,
            agent_environment: None,
            agent_registry: None,
            temp_dir: std::env::temp_dir(),
            system_root: PathBuf::from("/"),
            settings: Vec::new(),
            time_zone: TimeZone::system(),
            file_index: Arc::new(PathIndex::build),
            remote_binaries: None,
            environment_server: None,
            machine_sampler: process_sampler(),
            open_requests: false,
            requests_to_app: false,
            inbox_page: crate::inbox::INBOX_PAGE,
            pty_host: Arc::new(crate::LocalPty),
            background_terminals: false,
            subagent_watch: crate::subagent_queue::Watch::Own,
            local_model_servers: LocalModelServers::Probe,
        }
    }
}

/// O amostrador do processo: o que lê o arquivo de [`MACHINE_SAMPLE_FILE_VAR`], quando a variável
/// existe, senão o da máquina real.
fn process_sampler() -> Arc<dyn MachineSampler> {
    match std::env::var_os(MACHINE_SAMPLE_FILE_VAR) {
        Some(file) => Arc::new(FileSampler::new(file)),
        None => Arc::new(SystemSampler::new()),
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("clock", &self.clock)
            .field("home", &self.home)
            .field("keys", &self.keys)
            .field("flush_interval", &self.flush_interval)
            .field("lease", &self.lease)
            .field("resume_check", &self.resume_check)
            .field("temp_dir", &self.temp_dir)
            .field("system_root", &self.system_root)
            .field("settings", &self.settings)
            .field("time_zone", &self.time_zone)
            .field("open_requests", &self.open_requests)
            .field("requests_to_app", &self.requests_to_app)
            .field("inbox_page", &self.inbox_page)
            .finish_non_exhaustive()
    }
}

impl Options {
    /// Troca o amostrador do monitor da máquina, como pelo falso dos testes, que nunca lê a
    /// máquina real.
    #[must_use]
    pub fn with_machine_sampler(mut self, sampler: impl MachineSampler) -> Self {
        self.machine_sampler = Arc::new(sampler);
        self
    }

    /// Replaces the pty of the interactive terminals (L13), as with a runner's.
    #[must_use]
    pub fn with_pty_host(mut self, host: impl crate::PtyHost) -> Self {
        self.pty_host = Arc::new(host);
        self
    }

    /// Troca o relógio do banco.
    #[must_use]
    pub fn with_clock(mut self, clock: impl Clock + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// Lê as variáveis de ambiente com `lookup`, no lugar das do processo: as chaves dos
    /// providers e o endereço da Anthropic (`ANTHROPIC_BASE_URL`).
    ///
    /// Um ambiente dado por busca não se enumera: a redação das variáveis do processo (J16 d)
    /// deixa de ver qualquer variável, até [`Options::with_env_vars`] dar a lista.
    #[must_use]
    pub fn with_env(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.env = Arc::new(lookup);
        self.env_vars = EnvVars::new(Vec::new);
        self
    }

    /// Acrescenta ao ambiente estas variáveis, que a busca por nome acha antes das que já havia e
    /// que são as únicas que o runtime enumera, como na redação das variáveis do processo (J16 d).
    #[must_use]
    pub fn with_env_vars<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        let vars: Arc<BTreeMap<String, String>> = Arc::new(
            vars.into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
        );
        let before = Arc::clone(&self.env);
        let listed = Arc::clone(&vars);
        self.env = Arc::new(move |name| listed.get(name).cloned().or_else(|| before(name)));
        self.env_vars = EnvVars::new(move || {
            vars.iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        });
        self
    }

    /// Troca a pasta home de onde vêm as instruções pessoais de `~` e de `~/.claude` (H16) e as
    /// chaves que o CLI do `OpenCode` guarda nela. As do diretório da instância vêm da
    /// [`crate::Instance`].
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Guarda a chave que cifra as credenciais da instância em `keys`, no lugar do keychain.
    #[must_use]
    pub fn with_key_source(mut self, keys: impl KeySource + 'static) -> Self {
        self.keys = SharedKeys::new(keys);
        self
    }

    /// Troca quanto o parcial da resposta espera entre uma gravação e outra; o fim de cada bloco
    /// grava na hora.
    #[must_use]
    pub const fn with_flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval;
        self
    }

    /// Troca o prazo da reserva de cada turno e de quanto em quanto tempo o runtime a renova
    /// enquanto o turno anda (H10).
    #[must_use]
    pub const fn with_turn_lease(mut self, ttl: Duration, renew_every: Duration) -> Self {
        self.lease = LeaseTiming { ttl, renew_every };
        self
    }

    /// Lets the agent run commands in the background (#175), for a runtime that outlives the
    /// turn, as the app's: a background command dies with the process. Without it, the
    /// `terminal` tool refuses `background`, as the reference does where it has none.
    #[must_use]
    pub const fn with_background_terminals(mut self, on: bool) -> Self {
        self.background_terminals = on;
        self
    }

    /// Whether the runtime looks for the local model servers, Ollama and LM Studio, on the ports
    /// of the settings (#213). On by default; the tests turn it off so the machine's own servers
    /// stay out of them.
    #[must_use]
    pub const fn with_local_model_servers(mut self, on: bool) -> Self {
        self.local_model_servers = if on {
            LocalModelServers::Probe
        } else {
            LocalModelServers::Skip
        };
        self
    }

    /// Watches the native subagents of the whole instance while the runtime lives (#189, L113),
    /// for a runtime that runs turns, as the app's and the `trama run`'s: it admits the children
    /// that a process that went down left queued, delivers the reports it left pending and closes
    /// the turns it left open, from the moment the runtime opens. Without it, the runtime admits
    /// only while children it queued wait.
    #[must_use]
    pub const fn with_subagent_recovery(mut self, on: bool) -> Self {
        self.subagent_watch = if on {
            crate::subagent_queue::Watch::Instance
        } else {
            crate::subagent_queue::Watch::Own
        };
        self
    }

    /// Recovers only the native subagents that descend from the threads the runtime is told of
    /// with [`crate::Runtime::recover_subagents_of`], as a `trama run` does (L121): it does not
    /// take over, nor wait for, the work another thread's process left.
    #[must_use]
    pub const fn with_descendant_subagent_recovery(mut self) -> Self {
        self.subagent_watch = crate::subagent_queue::Watch::Descendants;
        self
    }

    /// Keeps each request that waits for the person open until someone answers it, for any view
    /// of the runtime to answer through [`crate::Runtime::open_requests`], even after the turn's
    /// reader dropped it (#138), as the app does. Without it, a request the reader drops is
    /// answered as nobody's: `cancelled`, `decline` or a tool that does not run.
    #[must_use]
    pub const fn with_open_requests(mut self, keep: bool) -> Self {
        self.open_requests = keep;
        self
    }

    /// Shows the requests that wait for the person in the instance's app, when it is open or opens
    /// while they wait, for the app to answer them too (#138), as the CLI that runs alone does.
    /// The runtime does not keep a request open for the app: one its reader drops closes there
    /// too. Meant for a runtime that does not own the app's socket.
    #[must_use]
    pub const fn with_requests_to_app(mut self, show: bool) -> Self {
        self.requests_to_app = show;
        self
    }

    /// Changes how many notifications a page of the Inbox brings, at least one, as the tests do
    /// to page through a few.
    #[must_use]
    pub const fn with_inbox_page(mut self, size: usize) -> Self {
        self.inbox_page = if size == 0 { 1 } else { size };
        self
    }

    /// Troca de quanto em quanto tempo um turno em `waiting` confere o relógio para ver se o
    /// horário de volta chegou.
    #[must_use]
    pub const fn with_resume_check(mut self, every: Duration) -> Self {
        self.resume_check = every;
        self
    }

    /// Troca a pasta temporária dos comandos do terminal: ela vira o `TMPDIR` deles e, com o
    /// sandbox ligado, é a única fora do checkout e dos caches onde eles escrevem (H13).
    #[must_use]
    pub fn with_temp_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.temp_dir = dir.into();
        self
    }

    /// Troca a raiz do sistema de onde o Trama confere os arquivos de administrador do Claude
    /// Code, como as managed settings e o `managed-mcp.json` (I60). O padrão é `/`; os testes
    /// passam uma pasta temporária, para nunca lerem os da máquina.
    #[must_use]
    pub fn with_system_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.system_root = root.into();
        self
    }

    /// Troca o fuso em que o registro de uso calcula o dia local de cada request (J20). O padrão é
    /// o fuso do sistema, o do `TZ` quando ele vem.
    #[must_use]
    pub fn with_time_zone(mut self, zone: TimeZone) -> Self {
        self.time_zone = zone;
        self
    }

    /// Dá `value` à setting `key` em todos os workspaces, na frente dos arquivos de settings da
    /// instância e do workspace, como uma flag do CLI (H31).
    #[must_use]
    pub fn with_setting(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.settings.push((key.to_owned(), value.into()));
        self
    }

    /// Troca a pasta onde o Trama procura o `trama-remote` de cada plataforma (J10). O padrão é a
    /// pasta do executável do processo.
    #[must_use]
    pub fn with_remote_binaries(mut self, dir: impl Into<PathBuf>) -> Self {
        self.remote_binaries = Some(dir.into());
        self
    }

    /// Troca o executável que serve o servidor MCP `trama-env` aos agentes ACP (J37), que o agente
    /// sobe com o subcomando escondido e a thread. O padrão é o executável do processo, o `trama`.
    #[must_use]
    pub fn with_environment_server(mut self, executable: impl Into<PathBuf>) -> Self {
        self.environment_server = Some(executable.into());
        self
    }

    /// Troca a montagem do índice dos caminhos de um checkout, que as referências `@` a arquivo
    /// e a busca fuzzy usam (J30). O padrão percorre o checkout respeitando o `.gitignore`; os
    /// testes seguram a montagem para conferir que um prompt sem `@` de arquivo não espera por ela.
    #[must_use]
    pub fn with_file_index(
        mut self,
        build: impl Fn(&Path) -> io::Result<PathIndex> + Send + Sync + 'static,
    ) -> Self {
        self.file_index = Arc::new(build);
        self
    }

    /// Sobe o Claude Agent só com estas variáveis, no lugar do ambiente do login shell da pessoa
    /// (G06). A chave de API da Anthropic continua de fora.
    #[must_use]
    pub fn with_agent_environment<K, V>(
        mut self,
        environment: impl IntoIterator<Item = (K, V)>,
    ) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.agent_environment = Some(
            environment
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        );
        self
    }

    /// Instala os adaptadores dos agentes conhecidos por este registry do ACP, com os binários
    /// vindos deste prefixo, no lugar dos públicos (#212), como nos testes.
    #[must_use]
    pub fn with_agent_registry(
        mut self,
        registry: impl Into<String>,
        releases: impl Into<String>,
    ) -> Self {
        self.agent_registry = Some((registry.into(), releases.into()));
        self
    }
}

/// As variáveis do processo com nome e valor em UTF-8; as outras ficam de fora.
fn process_vars() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// A fonte da chave das credenciais, dividida entre os clones das opções.
#[derive(Debug, Clone)]
pub struct SharedKeys(Arc<dyn KeySource>);

impl SharedKeys {
    pub fn new(keys: impl KeySource + 'static) -> Self {
        Self(Arc::new(keys))
    }
}

impl KeySource for SharedKeys {
    fn load(&self) -> Result<Option<CipherKey>, KeyError> {
        self.0.load()
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        self.0.store(key)
    }
}
