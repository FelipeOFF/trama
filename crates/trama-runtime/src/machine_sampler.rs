//! O amostrador do monitor da máquina (K26 do grill do M5b): a seam que os testes trocam por um
//! amostrador falso, para nunca lerem a máquina real.
//!
//! O real usa o `sysinfo` para a CPU, a memória e o swap, e o `statvfs` do `rustix` para o disco.
//! O [`FileSampler`] lê a amostra de um arquivo JSON, para os testes de ponta a ponta do binário.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use serde::Deserialize;

use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, System};
use trama_core::MachineResource;

/// A variável com o arquivo JSON de onde o processo lê as amostras da máquina, no lugar da
/// máquina real: a seam dos testes de ponta a ponta do binário.
pub const MACHINE_SAMPLE_FILE_VAR: &str = "TRAMA_MACHINE_SAMPLE_FILE";

/// Quantos bytes tem um GiB.
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Mede a máquina. Roda numa thread de bloqueio, fora do turno.
pub trait MachineSampler: Send + Sync + 'static {
    /// A medida dos recursos de `measure`; o disco é o menor espaço livre entre `folders`. Um
    /// recurso que não pôde ser medido fica `None`.
    fn sample(&self, measure: &[MachineResource], folders: &[PathBuf]) -> MachineSample;
}

/// Uma amostra da máquina.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MachineSample {
    /// A CPU usada desde a amostra anterior, em percentual.
    pub cpu_percent: Option<f64>,
    /// A memória usada, em percentual: o total menos o disponível.
    pub memory_percent: Option<f64>,
    /// O swap usado, em percentual.
    pub swap_percent: Option<f64>,
    /// Os GiB livres no menor espaço entre as pastas.
    pub disk_free_gib: Option<f64>,
    /// Os núcleos da máquina.
    pub cores: u32,
}

impl MachineSample {
    /// A medida de um recurso.
    pub const fn of(&self, resource: MachineResource) -> Option<f64> {
        match resource {
            MachineResource::Cpu => self.cpu_percent,
            MachineResource::Memory => self.memory_percent,
            MachineResource::Disk => self.disk_free_gib,
            MachineResource::Swap => self.swap_percent,
        }
    }
}

/// O amostrador que lê cada amostra de um arquivo JSON com os campos de [`MachineSample`].
///
/// Os testes do binário trocam com ele a máquina real pela que escolhem. Sem o arquivo, ou com
/// um arquivo que não vale, a amostra sai vazia.
#[derive(Debug, Clone)]
pub struct FileSampler {
    file: PathBuf,
}

impl FileSampler {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into() }
    }
}

impl MachineSampler for FileSampler {
    fn sample(&self, measure: &[MachineResource], _folders: &[PathBuf]) -> MachineSample {
        let sample: MachineSample = std::fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        MachineSample {
            cpu_percent: sample
                .cpu_percent
                .filter(|_| measure.contains(&MachineResource::Cpu)),
            memory_percent: sample
                .memory_percent
                .filter(|_| measure.contains(&MachineResource::Memory)),
            swap_percent: sample
                .swap_percent
                .filter(|_| measure.contains(&MachineResource::Swap)),
            disk_free_gib: sample
                .disk_free_gib
                .filter(|_| measure.contains(&MachineResource::Disk)),
            cores: sample.cores,
        }
    }
}

/// O amostrador da máquina real. O `sysinfo` só começa a ler a máquina na primeira amostra.
#[derive(Default)]
pub struct SystemSampler {
    system: Mutex<Option<(System, Instant)>>,
}

impl SystemSampler {
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for SystemSampler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemSampler").finish_non_exhaustive()
    }
}

impl MachineSampler for SystemSampler {
    fn sample(&self, measure: &[MachineResource], folders: &[PathBuf]) -> MachineSample {
        let cores = std::thread::available_parallelism()
            .map_or(1, |cores| u32::try_from(cores.get()).unwrap_or(u32::MAX));
        let mut sample = MachineSample {
            cores,
            ..MachineSample::default()
        };
        let Ok(mut guard) = self.system.lock() else {
            return sample;
        };
        let first = guard.is_none();
        let (system, refreshed) = guard.get_or_insert_with(|| (System::new(), Instant::now()));
        if measure.contains(&MachineResource::Cpu) {
            // A CPU sai da diferença entre duas leituras: na primeira, ou perto demais da
            // anterior, ela não vale.
            let valid = !first && refreshed.elapsed() >= MINIMUM_CPU_UPDATE_INTERVAL;
            system.refresh_cpu_usage();
            *refreshed = Instant::now();
            sample.cpu_percent = valid.then(|| f64::from(system.global_cpu_usage()));
        }
        if measure.contains(&MachineResource::Memory) || measure.contains(&MachineResource::Swap) {
            system.refresh_memory();
        }
        if measure.contains(&MachineResource::Memory) {
            let used = system
                .total_memory()
                .saturating_sub(system.available_memory());
            sample.memory_percent = percent(used, system.total_memory());
        }
        if measure.contains(&MachineResource::Swap) {
            sample.swap_percent = percent(system.used_swap(), system.total_swap());
        }
        if measure.contains(&MachineResource::Disk) {
            sample.disk_free_gib = folders
                .iter()
                .filter_map(|folder| free_gib(folder))
                .reduce(f64::min);
        }
        sample
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "O percentual não precisa da precisão de um u64."
)]
fn percent(used: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| used as f64 * 100.0 / total as f64)
}

/// Os GiB livres para quem não é root no volume da pasta.
#[allow(
    clippy::cast_precision_loss,
    reason = "Os GiB livres não precisam da precisão de um u64."
)]
fn free_gib(folder: &Path) -> Option<f64> {
    let stat = rustix::fs::statvfs(folder).ok()?;
    let bytes = stat.f_bavail.saturating_mul(stat.f_frsize);
    Some(bytes as f64 / GIB)
}
