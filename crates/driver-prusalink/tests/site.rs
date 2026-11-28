//! An agent runs a Job on a Prusa printer through PrusaLink.

mod common;

use common::FakePrusaLink;
use terramold_agent::{AgentConfig, Site};
use terramold_driver_prusalink::{PrusaLinkConfig, PrusaLinkDriver};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Input, Job, JobPhase, Machine, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";

#[test]
fn an_agent_runs_a_job_to_success_through_prusalink() {
    let limits = FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    };
    let mut machine = Machine::new("mk4");
    machine.unattended = true;
    machine.fdm_limits = Some(limits);
    machine
        .status
        .conditions
        .set("BuildPlateClear", ConditionStatus::True);
    let driver = PrusaLinkDriver::new(
        FakePrusaLink::new(),
        PrusaLinkConfig {
            fdm_limits: Some(limits),
            ..PrusaLinkConfig::default()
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

    site.driver_mut().transport_mut().end("FINISHED");
    site.reconcile(2.0);
    assert_eq!(
        site.job("bracket").unwrap().status.phase,
        JobPhase::Succeeded
    );
}
