//! O amostrador falso do monitor da máquina: devolve a amostra que o teste escolhe, sem nunca ler
//! a máquina real, e pode ficar preso até o teste soltá-lo.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use trama_core::MachineResource;
use trama_runtime::{MachineSample, MachineSampler};

/// A máquina falsa. Sem amostra escolhida, ela não mede nada.
#[derive(Clone, Default)]
pub struct FakeMachine {
    state: Arc<Mutex<State>>,
    released: Arc<Condvar>,
    samples: Arc<AtomicUsize>,
}

#[derive(Default)]
struct State {
    sample: MachineSample,
    folders: Vec<PathBuf>,
    blocked: bool,
}

impl FakeMachine {
    /// Uma máquina com a memória em `percent`, 8 núcleos e o resto sem medida.
    pub fn memory(percent: f64) -> Self {
        let machine = Self::default();
        machine.set(MachineSample {
            memory_percent: Some(percent),
            cores: 8,
            ..MachineSample::default()
        });
        machine
    }

    /// Troca a amostra das próximas medidas.
    pub fn set(&self, sample: MachineSample) {
        self.state.lock().unwrap().sample = sample;
    }

    /// Troca só a memória.
    pub fn set_memory(&self, percent: f64) {
        self.state.lock().unwrap().sample.memory_percent = Some(percent);
    }

    /// Quantas amostras o monitor já tirou.
    pub fn samples(&self) -> usize {
        self.samples.load(Ordering::SeqCst)
    }

    /// As pastas de todas as amostras até agora, sem repetir: uma amostra depois do fim do turno,
    /// que mede só a instância, não apaga as do turno.
    pub fn folders(&self) -> Vec<PathBuf> {
        self.state.lock().unwrap().folders.clone()
    }

    /// Prende as próximas amostras até [`FakeMachine::release`].
    pub fn block(&self) {
        self.state.lock().unwrap().blocked = true;
    }

    pub fn release(&self) {
        self.state.lock().unwrap().blocked = false;
        self.released.notify_all();
    }

    /// Espera o monitor tirar mais `count` amostras.
    pub fn wait_samples(&self, count: usize) {
        let target = self.samples() + count;
        let started = std::time::Instant::now();
        while self.samples() < target {
            assert!(
                started.elapsed() < super::PATIENCE,
                "o monitor não tirou as amostras a tempo"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

impl MachineSampler for FakeMachine {
    fn sample(&self, measure: &[MachineResource], folders: &[PathBuf]) -> MachineSample {
        let mut state = self.state.lock().unwrap();
        while state.blocked {
            state = self.released.wait(state).unwrap();
        }
        for folder in folders {
            if !state.folders.contains(folder) {
                state.folders.push(folder.clone());
            }
        }
        let sample = state.sample.clone();
        drop(state);
        self.samples.fetch_add(1, Ordering::SeqCst);
        let kept = |resource, value: Option<f64>| value.filter(|_| measure.contains(&resource));
        MachineSample {
            cpu_percent: kept(MachineResource::Cpu, sample.cpu_percent),
            memory_percent: kept(MachineResource::Memory, sample.memory_percent),
            swap_percent: kept(MachineResource::Swap, sample.swap_percent),
            disk_free_gib: kept(MachineResource::Disk, sample.disk_free_gib),
            cores: sample.cores,
        }
    }
}
