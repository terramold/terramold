//! A Job that needs materials starts only once the machine has them
//! loaded, as its loadout or an operator says.

use terramold_agent::{AgentConfig, Site};
use terramold_driver_sim::{SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::loadout::{Loadout, MaterialNeed, Slot, Source};
use terramold_model::{ConditionStatus, Input, Job, JobPhase, Machine, TaskKind, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\n";

fn site() -> Site<SimulatedMachine> {
    let mut m = Machine::new("p1s");
    m.unattended = true;
    m.fdm_limits = Some(FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    });
    m.status
        .conditions
        .set("BuildPlateClear", ConditionStatus::True);
    let mut site = Site::new(
        m,
        SimulatedMachine::new(SimConfig::default()),
        AgentConfig::default(),
    );
    site.add_input("mem://part.gcode", GCODE.to_vec());
    site
}

fn job(material: &str) -> Job {
    let mut job = Job::new(
        "hinge",
        "fdm",
        Input::new(
            "toolpath",
            "mem://part.gcode",
            &digest::sha256(GCODE),
            "text/x-gcode",
        ),
    );
    job.materials = vec![MaterialNeed {
        material: material.into(),
        color: None,
    }];
    job
}

fn loaded(material: &str) -> Loadout {
    Loadout {
        slots: vec![Slot {
            index: 0,
            material: material.into(),
            color: None,
            source: Source::Driver,
        }],
    }
}

#[test]
fn a_job_waits_for_its_material_and_asks_for_it() {
    let mut site = site();
    site.set_loadout(loaded("PETG"));
    site.submit(job("PLA")).unwrap();
    site.reconcile(1.0);
    assert_eq!(site.job("hinge").unwrap().status.phase, JobPhase::Scheduled);
    assert!(site.open_tasks().any(|t| t.kind == TaskKind::LoadMaterial));
    assert_eq!(site.driver().physical_starts(), 0);

    site.set_loadout(loaded("PLA"));
    site.reconcile(2.0);
    assert_eq!(site.job("hinge").unwrap().status.phase, JobPhase::Running);
}

#[test]
fn a_matching_loadout_starts_at_once() {
    let mut site = site();
    site.set_loadout(loaded("PLA"));
    site.submit(job("pla")).unwrap();
    site.reconcile(1.0);
    assert_eq!(site.job("hinge").unwrap().status.phase, JobPhase::Running);
    assert!(!site.open_tasks().any(|t| t.kind == TaskKind::LoadMaterial));
}

#[test]
fn an_operator_who_loads_the_material_lets_the_job_start() {
    let mut site = site();
    site.submit(job("PLA")).unwrap();
    site.reconcile(1.0);
    let task = site
        .open_tasks()
        .find(|t| t.kind == TaskKind::LoadMaterial)
        .unwrap()
        .name
        .clone();
    site.complete_task(&task).unwrap();
    site.reconcile(2.0);
    assert_eq!(site.job("hinge").unwrap().status.phase, JobPhase::Running);
    assert_eq!(site.machine().loadout.slots[0].source, Source::Operator);
}

#[test]
fn a_job_without_materials_ignores_the_loadout() {
    let mut site = site();
    let mut plain = job("PLA");
    plain.materials.clear();
    site.submit(plain).unwrap();
    site.reconcile(1.0);
    assert_eq!(site.job("hinge").unwrap().status.phase, JobPhase::Running);
}
