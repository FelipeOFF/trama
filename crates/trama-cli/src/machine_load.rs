//! O aviso do monitor da máquina (K28 do grill do M5b) numa linha, no `trama run` e no
//! `trama thread show`.

use std::fmt::Write as _;

use trama_core::{MachineLoad, MachineResource};

/// O uso da máquina numa linha: os recursos fora do `ok` e os turnos abertos, ou a volta ao
/// normal.
pub fn describe(load: &MachineLoad) -> String {
    if load.is_normal() {
        return "máquina: uso normal de novo".to_owned();
    }
    let mut line = "máquina: ".to_owned();
    for resource in &load.resources {
        let (value, limit) = (resource.value, resource.limit);
        let _ = match resource.resource {
            MachineResource::Cpu => write!(line, "CPU {value}% (teto {limit}%), "),
            MachineResource::Memory => write!(line, "memória {value}% (teto {limit}%), "),
            MachineResource::Swap => write!(line, "swap {value}% (teto {limit}%), "),
            MachineResource::Disk => {
                write!(line, "disco com {value} GiB livres (mínimo {limit} GiB), ")
            }
        };
    }
    match load.turns_open {
        1 => line.push_str("1 turno aberto"),
        turns => {
            let _ = write!(line, "{turns} turnos abertos");
        }
    }
    line
}

#[cfg(test)]
#[path = "machine_load_tests.rs"]
mod tests;
