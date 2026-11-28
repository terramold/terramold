//! An agent runs a Job on a Klipper printer through the Moonraker driver.

mod common;

use common::FakeMoonraker;
use terramold_agent::{AgentConfig, Site};
use terramold_driver_moonraker::{MoonrakerConfig, MoonrakerDriver};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Input, Job, JobPhase, Machine, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";

#[test]
fn an_agent_runs_a_job_to_success_on_a_klipper_printer() {
    let limits = FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    };
    let mut machine = Machine::new("voron");
    machine.unattended = true;
    machine.fdm_limits = Some(limits);
    machine
        .status
        .conditions
        .set("BuildPlateClear", ConditionStatus::True);
    let driver = MoonrakerDriver::new(
        FakeMoonraker::new(),
        MoonrakerConfig {
            fdm_limits: Some(limits),
        },
    );
    let mut site = Site::new(machine, driver, AgentConfig::default());
    site.add_input("mem://part.gcode", GCODE.to_vec());
    site.submit(Job::new(
        "bracket",
        "fdm",
        Input::new(
            "toolpath",
            "mem://part.gcode",
            &digest::sha256(GCODE),
            "text/x-gcode",
        ),
    ))
    .unwrap();

    site.reconcile(0.0);
    site.reconcile(1.0);
    assert_eq!(site.job("bracket").unwrap().status.phase, JobPhase::Running);

    site.driver_mut().transport_mut().finish("complete");
    site.reconcile(2.0);
    assert_eq!(
        site.job("bracket").unwrap().status.phase,
        JobPhase::Succeeded
    );
    assert_eq!(site.driver().transport().count("/printer/print/start"), 1);
}
