// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::{LoadLevel, ResourceLoad};

use super::*;

fn load(resources: &[(MachineResource, u64, u64)], turns_open: u32) -> MachineLoad {
    MachineLoad {
        resources: resources
            .iter()
            .map(|&(resource, value, limit)| ResourceLoad {
                resource,
                level: LoadLevel::Above,
                value,
                limit,
            })
            .collect(),
        turns_open,
        cores: 8,
    }
}

#[test]
fn each_resource_reads_with_its_limit_and_the_open_turns() {
    assert_eq!(
        describe(&load(&[(MachineResource::Memory, 91, 90)], 3)),
        "máquina: memória 91% (teto 90%), 3 turnos abertos"
    );
    assert_eq!(
        describe(&load(
            &[
                (MachineResource::Cpu, 97, 90),
                (MachineResource::Disk, 14, 20),
                (MachineResource::Swap, 93, 90),
            ],
            1
        )),
        "máquina: CPU 97% (teto 90%), disco com 14 GiB livres (mínimo 20 GiB), swap 93% (teto \
         90%), 1 turno aberto"
    );
}

#[test]
fn the_return_to_normal_reads_in_one_line() {
    assert_eq!(describe(&load(&[], 2)), "máquina: uso normal de novo");
}
