//! The FlashForge drivers: the LAN-mode HTTP API of the Adventurer 5M,
//! AD5X and Creator 5, and the older TCP interface of earlier models.

mod common;

use std::collections::VecDeque;

use common::{CHECK_CODE, FakeFlashForge, SERIAL};
use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, Operation, StagedInput, StartConfirmation,
    StartOutcome,
};
use terramold_driver_flashforge::legacy::{LegacyDriver, LegacyLink};
use terramold_driver_flashforge::{FlashForgeConfig, FlashForgeDriver, LinkError, attempt_file};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"M104 S220\nM140 S60\nG28\nG1 X10\n";

fn input(bytes: &[u8]) -> StagedInput {
    StagedInput {
        name: "part".into(),
        digest: digest::sha256(bytes),
        bytes: bytes.to_vec(),
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/ad5m".into(),
        job: "clip".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "clip",
        "ad5m",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

fn config() -> FlashForgeConfig {
    FlashForgeConfig {
        serial: SERIAL.into(),
        check_code: CHECK_CODE.into(),
        fdm_limits: Some(FdmLimits {
            max_nozzle_temperature: 280.0,
            max_bed_temperature: 110.0,
        }),
        level_before_print: false,
    }
}

fn staged() -> FlashForgeDriver<FakeFlashForge> {
    let mut driver = FlashForgeDriver::new(FakeFlashForge::new(), config());
    driver.stage(&input(GCODE)).unwrap();
    driver
}

#[test]
fn describes_a_controlled_printer() {
    let d = FlashForgeDriver::new(FakeFlashForge::new(), config()).describe();
    assert_eq!(d.driver_type, "flashforge");
    assert_eq!(d.integration, Integration::Controlled);
    assert_eq!(d.execution, Execution::Onboard);
    assert_eq!(d.start_confirmation, StartConfirmation::Confirmed);
    assert!(d.operations.contains(&Operation::Pause));
}

#[test]
fn a_ready_printer_is_idle() {
    let mut driver = FlashForgeDriver::new(FakeFlashForge::new(), config());
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert!(seen.attempt.is_none());
}

#[test]
fn a_wrong_check_code_is_refused() {
    let mut cfg = config();
    cfg.check_code = "nope".into();
    let mut driver = FlashForgeDriver::new(FakeFlashForge::new(), cfg);
    assert_eq!(
        driver.observe(),
        Err(DriverError::Refused("WrongCheckCode".into()))
    );
}

#[test]
fn a_start_uploads_the_attempt_file_and_prints_it() {
    let mut driver = staged();
    assert_eq!(driver.start(&permit("a/1"), "part"), StartOutcome::Accepted);
    let file = attempt_file(&AttemptId::from("a/1"));
    assert_eq!(file, "tm-a~2F1.gcode");
    let fake = driver.transport();
    assert_eq!(fake.files.get(&file).map(Vec::as_slice), Some(GCODE));
    assert_eq!(fake.prints, vec![file.clone()]);
    let header = |name: &str| {
        fake.upload_headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(header("printNow").as_deref(), Some("false"));
    assert_eq!(header("levelingBeforePrint").as_deref(), Some("false"));

    driver.transport_mut().progress = 0.25;
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("a/1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert_eq!(attempt.progress, 0.25);
}

#[test]
fn a_second_start_prints_nothing_more_even_after_a_restart() {
    let mut driver = staged();
    driver.start(&permit("a1"), "part");
    assert_eq!(driver.start(&permit("a1"), "part"), StartOutcome::Accepted);
    let fake = std::mem::take(driver.transport_mut());
    let mut again = FlashForgeDriver::new(fake, config());
    again.stage(&input(GCODE)).unwrap();
    assert_eq!(again.start(&permit("a1"), "part"), StartOutcome::Accepted);
    assert_eq!(again.transport().prints.len(), 1);
}

#[test]
fn a_busy_printer_rejects_another_attempt() {
    let mut driver = staged();
    driver.transport_mut().status = "printing".into();
    driver.transport_mut().file = "someone-else.gcode".into();
    assert_eq!(
        driver.start(&permit("a1"), "part"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert!(driver.observe().unwrap().attempt.is_none());
}

#[test]
fn the_end_of_a_print_is_reported() {
    let mut driver = staged();
    driver.start(&permit("a1"), "part");
    driver.transport_mut().status = "completed".into();
    let attempt = driver.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Succeeded);
    assert_eq!(attempt.progress, 1.0);

    driver.transport_mut().status = "error".into();
    assert!(matches!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Failed { .. }
    ));
}

#[test]
fn pause_resume_and_cancel_go_through_job_control() {
    let mut driver = staged();
    driver.start(&permit("a1"), "part");
    let id = AttemptId::from("a1");
    driver.pause(&id).unwrap();
    assert_eq!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Paused
    );
    driver.resume(&id).unwrap();
    driver.cancel(&id).unwrap();
    assert_eq!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
    assert_eq!(
        driver.transport().controls,
        vec!["pause", "continue", "cancel"]
    );
    assert_eq!(
        driver.pause(&AttemptId::from("b")),
        Err(DriverError::Refused("NotCurrentAttempt".into()))
    );
}

#[test]
fn inputs_beyond_the_limits_are_refused() {
    let mut driver = FlashForgeDriver::new(FakeFlashForge::new(), config());
    assert!(matches!(
        driver.stage(&input(b"M140 S130\n")),
        Err(DriverError::Refused(r)) if r.starts_with("LimitExceeded")
    ));
}

#[test]
fn an_unreachable_printer_rejects_the_start() {
    let mut driver = staged();
    driver.transport_mut().reachable = false;
    assert_eq!(
        driver.start(&permit("a1"), "part"),
        StartOutcome::Rejected {
            reason: "Unreachable".into()
        }
    );
}

/// An older printer's TCP interface, answering from a script.
struct Script {
    answers: VecDeque<(&'static str, &'static str)>,
    sent: Vec<String>,
}

impl LegacyLink for Script {
    fn command(&mut self, command: &str) -> Result<String, LinkError> {
        self.sent.push(command.to_owned());
        match self.answers.front() {
            Some((expected, _)) if *expected == command => {
                Ok(self.answers.pop_front().unwrap().1.to_owned())
            }
            _ => Err(LinkError::Lost("no answer".into())),
        }
    }
}

const STATUS_PRINTING: &str = "CMD M119 Received.\r\nEndstop: X-max:0 Y-max:0 Z-max:0\r\nMachineStatus: BUILDING_FROM_SD\r\nMoveMode: MOVING\r\nStatus: S:1 L:0 J:0 F:0\r\nLED: 1\r\nCurrentFile: cube.gx\r\nok\r\n";

#[test]
fn an_older_printer_is_observed_over_tcp() {
    let mut driver = LegacyDriver::new(Script {
        answers: VecDeque::from([
            (
                "~M601 S1",
                "CMD M601 Received.\r\nControl Success.\r\nok\r\n",
            ),
            ("~M119", STATUS_PRINTING),
            (
                "~M27",
                "CMD M27 Received.\r\nSD printing byte 30/100\r\nok\r\n",
            ),
        ]),
        sent: Vec::new(),
    });
    let d = driver.describe();
    assert_eq!(d.driver_type, "flashforge-legacy");
    assert_eq!(d.integration, Integration::Observed);
    assert_eq!(d.operations, vec![Operation::Observe]);
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    // A person started it, so it is no attempt of Terramold's.
    assert!(seen.attempt.is_none());
    assert_eq!(driver.progress(), Some(0.3));
    assert_eq!(
        driver.start(&permit("a1"), "part"),
        StartOutcome::Rejected {
            reason: "NotSupported".into()
        }
    );
}

#[test]
fn an_older_printer_that_does_not_answer_is_unreachable() {
    let mut driver = LegacyDriver::new(Script {
        answers: VecDeque::new(),
        sent: Vec::new(),
    });
    assert_eq!(driver.observe(), Err(DriverError::Unreachable));
}
