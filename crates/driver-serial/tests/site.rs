//! An agent runs a Job on a Marlin printer over a serial line.

mod common;

use std::time::Duration;

use common::{Firmware, Kind, wait_until};
use terramold_agent::{AgentConfig, Site};
use terramold_driver::Driver;
use terramold_driver_serial::{Dialect, LinkConfig, SerialDriver};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Input, Job, JobPhase, Machine, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";

#[test]
fn an_agent_runs_a_job_to_success_over_a_serial_line() {
    let limits = FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    };
    let mut machine = Machine::new("ender-3");
    machine.unattended = true;
    machine.fdm_limits = Some(limits);
    machine
        .status
        .conditions
        .set("BuildPlateClear", ConditionStatus::True);
    let (firmware, port) = Firmware::new(Kind::Marlin);
    let link = LinkConfig {
        reply_timeout: Duration::from_millis(400),
        heartbeat_interval: Duration::from_millis(20),
    };
    let mut driver = SerialDriver::new(
        port,
        Dialect::Marlin {
            fdm_limits: Some(limits),
        },
        link,
    );
    wait_until("the link is up", || driver.observe().is_ok());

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

    let mut now = 0.0;
    wait_until("the job succeeds", || {
        site.reconcile(now);
        now += 1.0;
        site.job("bracket").unwrap().status.phase == JobPhase::Succeeded
    });
    assert_eq!(
        firmware.program(),
        ["M140 S60", "M109 S215", "G28", "G1 X10", "M400"]
    );
}
