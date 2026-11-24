//! O uso da máquina (K26 a K30 do grill do M5b): os recursos que o monitor mede, os níveis de cada
//! um e a histerese que impede o nível de oscilar perto do limiar.
//!
//! O nível sobe na hora em que a medida passa do limiar e desce só depois de
//! [`SAMPLES_TO_DESCEND`] amostras seguidas abaixo do limiar menos [`HYSTERESIS`] pontos; no
//! disco, medido em GiB livres, acima do limiar mais [`HYSTERESIS`] GiB.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Quantas amostras seguidas abaixo do limiar fazem o nível descer.
pub const SAMPLES_TO_DESCEND: u8 = 3;

/// A folga da descida: pontos percentuais, ou GiB no disco.
pub const HYSTERESIS: f64 = 2.0;

/// Um recurso que o monitor mede.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineResource {
    /// A CPU, em percentual, pela média das últimas amostras.
    Cpu,
    /// A memória usada, em percentual: o total menos o disponível.
    Memory,
    /// O disco, em GiB livres.
    Disk,
    /// O swap usado, em percentual.
    Swap,
}

/// O nível de uso de um recurso.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadLevel {
    /// Longe do teto.
    Ok,
    /// Perto do teto: a partir do teto menos a margem.
    Near,
    /// No teto ou acima dele.
    Above,
}

/// Um recurso fora do nível `ok`, como a pessoa e o agente o veem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLoad {
    pub resource: MachineResource,
    pub level: LoadLevel,
    /// A medida arredondada: o percentual usado, ou os GiB livres no disco.
    pub value: u64,
    /// O teto em percentual, ou o mínimo de GiB livres no disco.
    pub limit: u64,
}

/// O uso da máquina num instante: os recursos fora do `ok`, os turnos abertos e os núcleos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineLoad {
    /// Os recursos em `perto` ou `acima`, na ordem de [`MachineResource`]. Vazio quando o uso
    /// voltou ao normal.
    pub resources: Vec<ResourceLoad>,
    /// Os turnos em `streaming` da instância, com a reserva viva.
    pub turns_open: u32,
    /// Os núcleos da máquina.
    pub cores: u32,
}

impl MachineLoad {
    /// Se todos os recursos estão em `ok`.
    pub const fn is_normal(&self) -> bool {
        self.resources.is_empty()
    }

    /// O nível de um recurso.
    pub fn level(&self, resource: MachineResource) -> LoadLevel {
        self.resources
            .iter()
            .find(|load| load.resource == resource)
            .map_or(LoadLevel::Ok, |load| load.level)
    }

    /// Se este uso é pior que `before` (K30): um recurso que vai a `acima`, vindo de `perto` ou de
    /// `ok`, ou qualquer recurso fora do `ok` quando antes estava tudo normal.
    pub fn is_worse_than(&self, before: Option<&Self>) -> bool {
        let Some(before) = before.filter(|before| !before.is_normal()) else {
            return !self.is_normal();
        };
        self.resources.iter().any(|load| {
            load.level == LoadLevel::Above && before.level(load.resource) != LoadLevel::Above
        })
    }

    /// O número de jobs paralelos sugerido (K29): os núcleos divididos pelos turnos abertos, no
    /// mínimo 1.
    pub fn jobs(&self) -> u32 {
        (self.cores / self.turns_open.max(1)).max(1)
    }
}

/// Os limiares dos níveis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// O teto em percentual da CPU, da memória e do swap.
    pub limit_percent: f64,
    /// A margem antes do teto: em pontos percentuais, ou em GiB no disco.
    pub warn_margin: f64,
    /// O mínimo de GiB livres no disco.
    pub disk_min_free_gib: f64,
}

impl Thresholds {
    /// O nível de uma medida sem histerese, como na subida.
    fn raw(&self, resource: MachineResource, value: f64) -> LoadLevel {
        self.level(resource, value, 0.0)
    }

    /// O nível de uma medida com a folga da descida.
    fn relaxed(&self, resource: MachineResource, value: f64) -> LoadLevel {
        self.level(resource, value, HYSTERESIS)
    }

    fn level(&self, resource: MachineResource, value: f64, slack: f64) -> LoadLevel {
        if resource == MachineResource::Disk {
            let min = self.disk_min_free_gib + slack;
            if value < min {
                LoadLevel::Above
            } else if value < min + self.warn_margin {
                LoadLevel::Near
            } else {
                LoadLevel::Ok
            }
        } else {
            let limit = self.limit_percent - slack;
            if value >= limit {
                LoadLevel::Above
            } else if value >= limit - self.warn_margin {
                LoadLevel::Near
            } else {
                LoadLevel::Ok
            }
        }
    }

    fn limit(&self, resource: MachineResource) -> f64 {
        if resource == MachineResource::Disk {
            self.disk_min_free_gib
        } else {
            self.limit_percent
        }
    }
}

/// O nível de cada recurso ao longo das amostras, com a histerese.
#[derive(Debug, Clone, Default)]
pub struct Levels {
    tracked: BTreeMap<MachineResource, Tracked>,
}

#[derive(Debug, Clone, Copy)]
struct Tracked {
    level: LoadLevel,
    value: f64,
    /// As amostras seguidas abaixo do nível atual, com a folga.
    below: u8,
    /// O nível mais alto da sequência abaixo, para onde o nível desce.
    landing: LoadLevel,
}

impl Levels {
    /// Conta uma amostra: a medida de cada recurso medido. Um recurso que sai da amostra sai dos
    /// níveis. Devolve se o nível de algum recurso mudou.
    pub fn observe(
        &mut self,
        sample: &BTreeMap<MachineResource, f64>,
        thresholds: &Thresholds,
    ) -> bool {
        let before = self.levels();
        self.tracked
            .retain(|resource, _| sample.contains_key(resource));
        for (&resource, &value) in sample {
            let raw = thresholds.raw(resource, value);
            let relaxed = thresholds.relaxed(resource, value);
            let tracked = self.tracked.entry(resource).or_insert(Tracked {
                level: LoadLevel::Ok,
                value,
                below: 0,
                landing: LoadLevel::Ok,
            });
            tracked.value = value;
            if raw > tracked.level {
                tracked.level = raw;
                tracked.below = 0;
            } else if relaxed < tracked.level {
                tracked.landing = if tracked.below == 0 {
                    relaxed
                } else {
                    tracked.landing.max(relaxed)
                };
                tracked.below += 1;
                if tracked.below >= SAMPLES_TO_DESCEND {
                    tracked.level = tracked.landing;
                    tracked.below = 0;
                }
            } else {
                tracked.below = 0;
            }
        }
        self.levels() != before
    }

    /// Os recursos fora do `ok`, com a última medida de cada um.
    pub fn loads(&self, thresholds: &Thresholds) -> Vec<ResourceLoad> {
        self.tracked
            .iter()
            .filter(|(_, tracked)| tracked.level != LoadLevel::Ok)
            .map(|(&resource, tracked)| ResourceLoad {
                resource,
                level: tracked.level,
                value: rounded(tracked.value, resource),
                limit: rounded(thresholds.limit(resource), resource),
            })
            .collect()
    }

    fn levels(&self) -> Vec<(MachineResource, LoadLevel)> {
        self.tracked
            .iter()
            .map(|(&resource, tracked)| (resource, tracked.level))
            .filter(|(_, level)| *level != LoadLevel::Ok)
            .collect()
    }
}

/// A medida em número inteiro: o percentual arredondado, ou os GiB livres para baixo, para o aviso
/// nunca prometer mais disco do que há.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "A medida é limitada a 0 e cabe num u64."
)]
fn rounded(value: f64, resource: MachineResource) -> u64 {
    let value = value.max(0.0);
    if resource == MachineResource::Disk {
        value.floor() as u64
    } else {
        value.round() as u64
    }
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;
