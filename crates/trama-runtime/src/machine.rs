//! O monitor do uso da máquina (K03, K26 a K30 do grill do M5b).
//!
//! Cada processo tem um monitor, vivo só enquanto ele executa algum turno: o primeiro turno que
//! abre começa a tarefa que mede a máquina a cada `machine.interval_ms`, e o último que fecha a
//! termina. Quando o nível de algum recurso muda, cada turno aberto recebe um
//! [`TurnEvent::MachineLoad`], para a pessoa, e guarda o aviso para o agente, que entra no
//! próximo resultado de tool ou, numa rodada sem tool, numa mensagem antes do request.
//!
//! O monitor só avisa: a amostra roda numa thread de bloqueio, e nenhum turno espera por ela.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use trama_core::machine::{Levels, Thresholds};
use trama_core::{ContentBlock, MachineLoad, MachineResource, Role, Turn, TurnId};

use crate::bridge::Bridge;
use crate::machine_sampler::MachineSampler;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::{RuntimeError, Settings, SettingsError, TurnEvent};

/// Quantas amostras de CPU entram na média.
const CPU_SAMPLES: usize = 3;

/// O que as settings `machine.*` decidem.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineSettings {
    /// O `machine.monitor`.
    pub monitor: bool,
    pub thresholds: Thresholds,
    /// O `machine.measure`.
    pub measure: Vec<MachineResource>,
    /// O `machine.interval_ms`.
    pub interval: Duration,
}

impl Default for MachineSettings {
    fn default() -> Self {
        Self {
            monitor: true,
            thresholds: Thresholds {
                limit_percent: 90.0,
                warn_margin: 5.0,
                disk_min_free_gib: 20.0,
            },
            measure: vec![
                MachineResource::Cpu,
                MachineResource::Memory,
                MachineResource::Disk,
            ],
            interval: Duration::from_millis(5_000),
        }
    }
}

impl MachineSettings {
    /// As settings do monitor, chave a chave: uma chave ausente fica no padrão, e uma com o
    /// valor do tipo errado fica no valor de `previous`, a última versão válida dela, com o
    /// problema na lista. Uma chave que não vale não mexe nas outras.
    pub fn read(settings: &Settings, previous: &Self) -> (Self, Vec<SettingsError>) {
        let defaults = Self::default();
        let mut keys = Keys {
            settings,
            problems: Vec::new(),
        };
        let percent = |value: u32| f64::from(value);
        let read = Self {
            monitor: keys.get(
                "machine.monitor",
                |on: bool| on,
                defaults.monitor,
                previous.monitor,
            ),
            thresholds: Thresholds {
                limit_percent: keys.get(
                    "machine.limit_percent",
                    percent,
                    defaults.thresholds.limit_percent,
                    previous.thresholds.limit_percent,
                ),
                warn_margin: keys.get(
                    "machine.warn_margin_percent",
                    percent,
                    defaults.thresholds.warn_margin,
                    previous.thresholds.warn_margin,
                ),
                disk_min_free_gib: keys.get(
                    "machine.disk_min_free_gib",
                    percent,
                    defaults.thresholds.disk_min_free_gib,
                    previous.thresholds.disk_min_free_gib,
                ),
            },
            measure: keys.get(
                "machine.measure",
                |measure: Vec<MachineResource>| measure,
                defaults.measure,
                previous.measure.clone(),
            ),
            interval: keys.get(
                "machine.interval_ms",
                |ms: u64| Duration::from_millis(ms.max(1)),
                defaults.interval,
                previous.interval,
            ),
        };
        (read, keys.problems)
    }
}

/// A leitura das chaves do monitor, com os problemas das que não valem.
struct Keys<'a> {
    settings: &'a Settings,
    problems: Vec<SettingsError>,
}

impl Keys<'_> {
    /// O valor de `key` convertido, `default` sem a chave e `previous` com um valor que não vale.
    fn get<T: DeserializeOwned, U>(
        &mut self,
        key: &str,
        convert: impl FnOnce(T) -> U,
        default: U,
        previous: U,
    ) -> U {
        match self.settings.get::<T>(key) {
            Ok(Some(value)) => convert(value),
            Ok(None) => default,
            Err(problem) => {
                self.problems.push(problem);
                previous
            }
        }
    }
}

/// O monitor do processo.
pub struct Machine {
    pub(crate) sampler: Arc<dyn MachineSampler>,
    state: Mutex<Watching>,
    /// A última versão válida de cada setting do monitor no processo.
    settings: Mutex<MachineSettings>,
}

impl std::fmt::Debug for Machine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Machine").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Watching {
    turns: BTreeMap<TurnId, Watcher>,
    task: Option<JoinHandle<()>>,
    levels: Levels,
    cpu: VecDeque<f64>,
    /// O uso da última mudança de nível, enquanto ele não é normal.
    current: Option<MachineLoad>,
}

struct Watcher {
    /// As pastas do turno: a raiz do checkout ou, num workspace virtual, cada membro (K38).
    roots: Vec<PathBuf>,
    events: mpsc::UnboundedSender<TurnEvent>,
    notices: Arc<MachineNotices>,
}

impl Machine {
    pub fn new(sampler: Arc<dyn MachineSampler>) -> Self {
        Self {
            sampler,
            state: Mutex::default(),
            settings: Mutex::default(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Watching> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Os avisos de um turno: a linha que o agente ainda não recebeu e as mudanças de nível que o
/// transcript ainda não gravou.
#[derive(Debug, Default)]
pub struct MachineNotices {
    /// Se o agente do turno é avisado: num turno ACP, só a pessoa é.
    agent: bool,
    state: Mutex<Notices>,
}

#[derive(Debug, Default)]
struct Notices {
    /// O uso que o agente terá visto quando receber a linha pendente.
    believed: Option<MachineLoad>,
    /// Se o agente recebeu alguma linha de uso alto que não foi desfeita.
    warned: bool,
    pending: Option<Pending>,
    /// As mudanças de nível que o transcript do turno ainda não gravou.
    records: Vec<MachineLoad>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Load(MachineLoad),
    Normal,
}

impl MachineNotices {
    fn state(&self) -> std::sync::MutexGuard<'_, Notices> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Conta uma mudança de nível: o agente recebe a linha quando o uso piorou em relação ao que
    /// ele sabe, e a volta ao normal quando foi avisado (K28, K30).
    fn changed(&self, load: &MachineLoad) {
        let mut state = self.state();
        state.records.push(load.clone());
        if !self.agent {
            return;
        }
        if load.is_normal() {
            if state.believed.take().is_some() {
                state.pending = state.warned.then_some(Pending::Normal);
            }
        } else if load.is_worse_than(state.believed.as_ref()) {
            state.believed = Some(load.clone());
            state.pending = Some(Pending::Load(load.clone()));
        }
    }

    /// As mudanças de nível que o transcript ainda não gravou.
    fn take_records(&self) -> Vec<MachineLoad> {
        std::mem::take(&mut self.state().records)
    }

    /// A linha para o agente, se há uma que ele ainda não recebeu.
    pub fn take_line(&self) -> Option<String> {
        let pending = {
            let mut state = self.state();
            let pending = state.pending.take()?;
            state.warned = matches!(pending, Pending::Load(_));
            pending
        };
        Some(agent_line(&pending))
    }
}

/// O registro de um turno no monitor, que sai quando o valor cai.
#[derive(Debug)]
pub struct MachineWatch {
    inner: Arc<Inner>,
    turn: TurnId,
    notices: Arc<MachineNotices>,
}

impl MachineWatch {
    /// Os avisos do turno.
    pub fn notices(&self) -> Arc<MachineNotices> {
        Arc::clone(&self.notices)
    }

    /// A linha para o agente, se há uma que ele ainda não recebeu.
    pub fn take_line(&self) -> Option<String> {
        self.notices.take_line()
    }
}

impl Drop for MachineWatch {
    fn drop(&mut self) {
        let mut state = self.inner.machine.state();
        state.turns.remove(&self.turn);
        if state.turns.is_empty() {
            if let Some(task) = state.task.take() {
                task.abort();
            }
            *state = Watching::default();
        }
    }
}

/// Registra o turno no monitor do processo, com as pastas dele (a raiz do checkout ou cada membro), e começa a tarefa que
/// mede a máquina se ele é o primeiro. Com `agent`, o agente do turno também é avisado. Quem
/// abre com o uso alto recebe o aviso em vigor, com a contagem de turnos de agora (K29).
pub async fn watch(
    inner: &Arc<Inner>,
    turn: TurnId,
    roots: Vec<PathBuf>,
    events: mpsc::UnboundedSender<TurnEvent>,
    agent: bool,
) -> MachineWatch {
    let notices = Arc::new(MachineNotices {
        agent,
        state: Mutex::default(),
    });
    let current = inner.machine.state().current.clone();
    let load = if let Some(mut current) = current {
        current.turns_open = inner.db.run(|db| db.streaming_turns()).await.unwrap_or(0);
        Some(current)
    } else {
        None
    };
    let mut state = inner.machine.state();
    if let Some(load) = &load {
        let _ = events.send(TurnEvent::MachineLoad(load.clone()));
        notices.changed(load);
    }
    state.turns.insert(
        turn,
        Watcher {
            roots,
            events,
            notices: Arc::clone(&notices),
        },
    );
    if state.task.is_none() {
        state.task = Some(tokio::spawn(monitor(Arc::clone(inner))));
    }
    drop(state);
    MachineWatch {
        inner: Arc::clone(inner),
        turn,
        notices,
    }
}

/// Mede a máquina a cada intervalo, até o último turno sair.
async fn monitor(inner: Arc<Inner>) {
    loop {
        let settings = machine_settings(&inner);
        if settings.monitor {
            sample(&inner, &settings).await;
        } else {
            let mut state = inner.machine.state();
            state.levels = Levels::default();
            state.cpu.clear();
            state.current = None;
        }
        tokio::time::sleep(settings.interval).await;
    }
}

/// As settings do monitor agora: cada chave que não vale fica na última versão válida dela, e as
/// outras valem como estão.
fn machine_settings(inner: &Inner) -> MachineSettings {
    let mut kept = inner
        .machine
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    match inner.live_settings(None) {
        Ok(settings) => {
            let (read, problems) = MachineSettings::read(&settings, &kept);
            for problem in problems {
                tracing::warn!(%problem, "machine monitor setting rejected; keeping its last valid value");
            }
            *kept = read;
        }
        Err(error) => {
            tracing::warn!(%error, "machine monitor settings are invalid; keeping the last valid ones");
        }
    }
    kept.clone()
}

/// Uma amostra: mede, conta nos níveis e, se algum nível mudou, avisa os turnos abertos.
async fn sample(inner: &Arc<Inner>, settings: &MachineSettings) {
    let mut folders = vec![inner.instance.dir().to_path_buf()];
    folders.extend(
        inner
            .machine
            .state()
            .turns
            .values()
            .flat_map(|watcher| watcher.roots.iter().cloned()),
    );
    let sampler = Arc::clone(&inner.machine.sampler);
    let measure = settings.measure.clone();
    let Ok(sample) = tokio::task::spawn_blocking(move || sampler.sample(&measure, &folders)).await
    else {
        return;
    };
    let changed = {
        let mut state = inner.machine.state();
        let mut measured = BTreeMap::new();
        for &resource in &settings.measure {
            let Some(mut value) = sample.of(resource) else {
                continue;
            };
            if resource == MachineResource::Cpu {
                state.cpu.push_back(value);
                while state.cpu.len() > CPU_SAMPLES {
                    state.cpu.pop_front();
                }
                #[allow(
                    clippy::cast_precision_loss,
                    reason = "A janela tem no máximo 3 amostras."
                )]
                let count = state.cpu.len() as f64;
                value = state.cpu.iter().sum::<f64>() / count;
            }
            measured.insert(resource, value);
        }
        state.levels.observe(&measured, &settings.thresholds)
    };
    if !changed {
        return;
    }
    let turns_open = inner.db.run(|db| db.streaming_turns()).await.unwrap_or(0);
    let mut state = inner.machine.state();
    let load = MachineLoad {
        resources: state.levels.loads(&settings.thresholds),
        turns_open,
        cores: sample.cores,
    };
    state.current = (!load.is_normal()).then(|| load.clone());
    for watcher in state.turns.values() {
        let _ = watcher.events.send(TurnEvent::MachineLoad(load.clone()));
        watcher.notices.changed(&load);
    }
}

/// Grava, antes do request da rodada, a linha que o agente ainda não recebeu, numa mensagem
/// `user` no fim do contexto (K28), com as mudanças de nível que o transcript ainda não tem, em
/// blocos que o modelo não lê.
pub async fn deliver(context: &TurnContext) -> Result<(), RuntimeError> {
    let line = context.machine.take_line();
    record(context, line).await
}

/// Grava no transcript as mudanças de nível que ele ainda não tem, depois de `line`, se há uma.
pub async fn record(context: &TurnContext, line: Option<String>) -> Result<(), RuntimeError> {
    save(
        &context.inner.db,
        &context.turn,
        line,
        &context.machine.notices,
    )
    .await
}

/// Grava no transcript do turno as mudanças de nível que ele ainda não tem, numa mensagem `user`
/// em blocos que o modelo não lê, depois de `line`, se há uma. Num turno ACP, `line` é sempre
/// `None`: o bloco fica só para a pessoa (K28).
pub async fn save(
    db: &Bridge,
    turn: &Turn,
    line: Option<String>,
    notices: &MachineNotices,
) -> Result<(), RuntimeError> {
    let content: Vec<ContentBlock> = line
        .map(|text| ContentBlock::Text { text })
        .into_iter()
        .chain(
            notices
                .take_records()
                .into_iter()
                .map(ContentBlock::Machine),
        )
        .collect();
    if content.is_empty() {
        return Ok(());
    }
    let (thread, id) = (turn.thread_id, turn.id);
    db.write(thread, move |db, version| {
        db.append_message(id, Role::User, content.clone(), version)
    })
    .await?;
    Ok(())
}

/// A linha `<machine-load>` para o agente.
fn agent_line(pending: &Pending) -> String {
    let Pending::Load(load) = pending else {
        return "<machine-load>Machine load is back to normal.</machine-load>".to_owned();
    };
    let mut line = "<machine-load>This machine is under load: ".to_owned();
    for (index, resource) in load.resources.iter().enumerate() {
        if index > 0 {
            line.push_str(", ");
        }
        let (value, limit) = (resource.value, resource.limit);
        let _ = match resource.resource {
            MachineResource::Cpu => write!(line, "CPU {value}% (limit {limit}%)"),
            MachineResource::Memory => write!(line, "memory {value}% (limit {limit}%)"),
            MachineResource::Swap => write!(line, "swap {value}% (limit {limit}%)"),
            MachineResource::Disk => {
                write!(line, "disk {value} GiB free (minimum {limit} GiB)")
            }
        };
    }
    let turns = match load.turns_open {
        1 => "1 turn open".to_owned(),
        turns => format!("{turns} turns open"),
    };
    let _ = write!(
        line,
        ", {turns}, {} cores. Use fewer parallel jobs (for example -j {}).</machine-load>",
        load.cores,
        load.jobs()
    );
    line
}
