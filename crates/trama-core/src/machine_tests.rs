#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use super::*;

const DEFAULTS: Thresholds = Thresholds {
    limit_percent: 90.0,
    warn_margin: 5.0,
    disk_min_free_gib: 20.0,
};

fn sample(pairs: &[(MachineResource, f64)]) -> BTreeMap<MachineResource, f64> {
    pairs.iter().copied().collect()
}

fn memory(levels: &mut Levels, value: f64) -> bool {
    levels.observe(&sample(&[(MachineResource::Memory, value)]), &DEFAULTS)
}

fn disk(levels: &mut Levels, free: f64) -> bool {
    levels.observe(&sample(&[(MachineResource::Disk, free)]), &DEFAULTS)
}

fn level_of(levels: &Levels, resource: MachineResource) -> LoadLevel {
    levels
        .loads(&DEFAULTS)
        .iter()
        .find(|load| load.resource == resource)
        .map_or(LoadLevel::Ok, |load| load.level)
}

#[test]
fn a_percent_resource_rises_at_once_from_the_limit_minus_the_margin_and_at_the_limit() {
    let mut levels = Levels::default();
    assert!(!memory(&mut levels, 84.9));
    assert_eq!(level_of(&levels, MachineResource::Memory), LoadLevel::Ok);
    assert!(memory(&mut levels, 85.0));
    assert_eq!(level_of(&levels, MachineResource::Memory), LoadLevel::Near);
    assert!(memory(&mut levels, 90.0));
    assert_eq!(
        levels.loads(&DEFAULTS),
        vec![ResourceLoad {
            resource: MachineResource::Memory,
            level: LoadLevel::Above,
            value: 90,
            limit: 90,
        }]
    );
}

#[test]
fn the_level_goes_down_only_after_three_samples_in_a_row_below_the_threshold_minus_two() {
    let mut levels = Levels::default();
    memory(&mut levels, 91.0);
    // 89 fica dentro da folga: não conta como abaixo.
    assert!(!memory(&mut levels, 89.0));
    assert!(!memory(&mut levels, 87.0));
    assert!(!memory(&mut levels, 87.0));
    // Uma amostra de volta acima da folga reinicia a contagem.
    assert!(!memory(&mut levels, 88.5));
    assert!(!memory(&mut levels, 87.0));
    assert!(!memory(&mut levels, 86.0));
    assert_eq!(level_of(&levels, MachineResource::Memory), LoadLevel::Above);
    assert!(memory(&mut levels, 87.9));
    assert_eq!(level_of(&levels, MachineResource::Memory), LoadLevel::Near);
}

#[test]
fn a_fall_far_below_lands_on_the_highest_level_of_the_three_samples() {
    let mut levels = Levels::default();
    memory(&mut levels, 95.0);
    memory(&mut levels, 50.0);
    memory(&mut levels, 84.0);
    assert!(memory(&mut levels, 40.0));
    assert_eq!(level_of(&levels, MachineResource::Memory), LoadLevel::Near);
    memory(&mut levels, 82.9);
    memory(&mut levels, 82.9);
    assert!(memory(&mut levels, 82.9));
    assert!(levels.loads(&DEFAULTS).is_empty());
}

#[test]
fn the_disk_warns_by_free_gib_and_comes_back_with_the_minimum_plus_two() {
    let mut levels = Levels::default();
    assert!(!disk(&mut levels, 25.0));
    assert!(disk(&mut levels, 24.9));
    assert_eq!(level_of(&levels, MachineResource::Disk), LoadLevel::Near);
    assert!(disk(&mut levels, 19.5));
    assert_eq!(
        levels.loads(&DEFAULTS),
        vec![ResourceLoad {
            resource: MachineResource::Disk,
            level: LoadLevel::Above,
            value: 19,
            limit: 20,
        }]
    );
    // Oscilando entre 20 e 22 GiB, o disco segue acima.
    for free in [20.5, 21.9, 20.1, 21.0, 21.5] {
        assert!(!disk(&mut levels, free));
    }
    disk(&mut levels, 22.0);
    disk(&mut levels, 23.0);
    assert!(disk(&mut levels, 22.5));
    assert_eq!(level_of(&levels, MachineResource::Disk), LoadLevel::Near);
    disk(&mut levels, 27.0);
    disk(&mut levels, 27.0);
    assert!(disk(&mut levels, 27.0));
    assert!(levels.loads(&DEFAULTS).is_empty());
}

#[test]
fn a_resource_left_out_of_the_sample_leaves_the_levels() {
    let mut levels = Levels::default();
    levels.observe(
        &sample(&[(MachineResource::Cpu, 95.0), (MachineResource::Swap, 99.0)]),
        &DEFAULTS,
    );
    assert_eq!(levels.loads(&DEFAULTS).len(), 2);
    assert!(levels.observe(&sample(&[(MachineResource::Cpu, 95.0)]), &DEFAULTS));
    assert_eq!(levels.loads(&DEFAULTS)[0].resource, MachineResource::Cpu);
    assert_eq!(levels.loads(&DEFAULTS).len(), 1);
}

fn load(resources: &[(MachineResource, LoadLevel)]) -> MachineLoad {
    MachineLoad {
        resources: resources
            .iter()
            .map(|&(resource, level)| ResourceLoad {
                resource,
                level,
                value: 0,
                limit: 0,
            })
            .collect(),
        turns_open: 3,
        cores: 8,
    }
}

#[test]
fn worse_is_any_load_after_normal_a_rise_to_above_or_a_new_resource_above() {
    use LoadLevel::{Above, Near};
    use MachineResource::{Cpu, Disk, Memory};
    let near = load(&[(Memory, Near)]);
    let above = load(&[(Memory, Above)]);
    assert!(near.is_worse_than(None));
    assert!(near.is_worse_than(Some(&load(&[]))));
    assert!(!load(&[]).is_worse_than(None));
    assert!(above.is_worse_than(Some(&near)));
    assert!(!near.is_worse_than(Some(&above)));
    assert!(!above.is_worse_than(Some(&above)));
    assert!(!load(&[(Memory, Near), (Cpu, Near)]).is_worse_than(Some(&near)));
    assert!(load(&[(Memory, Above), (Disk, Above)]).is_worse_than(Some(&above)));
}

#[test]
fn the_jobs_hint_divides_the_cores_by_the_open_turns_with_at_least_one() {
    let mut machine = load(&[]);
    assert_eq!(machine.jobs(), 2);
    machine.turns_open = 0;
    assert_eq!(machine.jobs(), 8);
    machine.turns_open = 20;
    assert_eq!(machine.jobs(), 1);
    machine.turns_open = 4;
    assert_eq!(machine.jobs(), 2);
    machine.cores = 9;
    assert_eq!(machine.jobs(), 2);
}
