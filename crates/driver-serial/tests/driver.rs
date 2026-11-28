//! The serial drivers against fake firmwares.

mod common;

use std::time::Duration;

use common::{FakePort, Firmware, Kind, wait_until};
use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, Operation, StagedInput, StartConfirmation,
    StartOutcome,
};
use terramold_driver_serial::{Dialect, GrblLimits, LinkConfig, SerialDriver};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"; sliced\nM140 S60\nM104 S215\nG28\nG1 X10 ; move\n";
const NC: &[u8] = b"(engrave)\nG21\nM3 S800\nG1 X10 F300\nM5\n";
const COOLDOWN: [&str; 5] = ["M410", "M104 S0", "M140 S0", "M107", "M84"];

fn link() -> LinkConfig {
    LinkConfig {
        reply_timeout: Duration::from_millis(400),
        heartbeat_interval: Duration::from_millis(20),
    }
}

fn fdm_limits() -> FdmLimits {
    FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    }
}

fn marlin_with(limits: Option<FdmLimits>) -> (Firmware, SerialDriver) {
    let (firmware, port) = Firmware::new(Kind::Marlin);
    let driver = SerialDriver::new(port, Dialect::Marlin { fdm_limits: limits }, link());
    (firmware, driver)
}

fn grbl_with(limits: Option<GrblLimits>) -> (Firmware, SerialDriver) {
    let (firmware, port) = Firmware::new(Kind::Grbl);
    let driver = SerialDriver::new(port, Dialect::Grbl { limits }, link());
    (firmware, driver)
}

fn ready(driver: &mut SerialDriver) {
    wait_until("the link is up", || driver.observe().is_ok());
}

fn marlin() -> (Firmware, SerialDriver) {
    let (firmware, mut driver) = marlin_with(Some(fdm_limits()));
    ready(&mut driver);
    driver.stage(&input(GCODE)).unwrap();
    (firmware, driver)
}

fn grbl() -> (Firmware, SerialDriver) {
    let (firmware, mut driver) = grbl_with(Some(GrblLimits {
        max_spindle_speed: 1000.0,
    }));
    ready(&mut driver);
    driver.stage(&input(NC)).unwrap();
    (firmware, driver)
}

fn input(bytes: &[u8]) -> StagedInput {
    StagedInput {
        name: "toolpath".into(),
        digest: digest::sha256(bytes),
        bytes: bytes.to_vec(),
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/printer-1".into(),
        job: "bracket".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "bracket",
        "printer-1",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

fn state(driver: &mut SerialDriver) -> Option<AttemptState> {
    driver.observe().ok()?.attempt.map(|a| a.state)
}

/// Waits until the firmware has received `n` program lines, so a test acts
/// while the line it holds is in flight.
fn sent(firmware: &Firmware, n: usize) {
    wait_until("the held line is sent", || firmware.program().len() >= n);
}

fn finished(driver: &mut SerialDriver, expected: AttemptState) {
    wait_until("the attempt ends", || {
        state(driver) == Some(expected.clone())
    });
}

#[test]
fn describes_controlled_drivers_that_stream_the_input() {
    for (driver_type, mut driver) in [("marlin-serial", marlin().1), ("grbl", grbl().1)] {
        let description = driver.describe();
        assert_eq!(description.driver_type, driver_type);
        assert_eq!(description.integration, Integration::Controlled);
        assert_eq!(description.execution, Execution::Streamed);
        assert_eq!(description.start_confirmation, StartConfirmation::Confirmed);
        assert!(
            !description.idempotent_start,
            "a restarted agent cannot recognise an attempt on a serial line"
        );
        assert!(description.operations.contains(&Operation::Cancel));
        assert_eq!(driver.observe().unwrap().phase, MachinePhase::Idle);
    }
}

#[test]
fn a_silent_line_is_unreachable() {
    let (firmware, mut driver) = marlin_with(Some(fdm_limits()));
    firmware.mute(true);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(driver.observe(), Err(DriverError::Unreachable));
    assert_eq!(
        driver.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
    firmware.mute(false);
    ready(&mut driver);
}

#[test]
fn staging_checks_the_digest_the_limits_and_settings_changes() {
    let (_, mut driver) = marlin_with(None);
    ready(&mut driver);
    assert_eq!(
        driver.stage(&input(GCODE)),
        Err(DriverError::Refused("MissingLimits".into()))
    );

    let (_, mut driver) = marlin_with(Some(fdm_limits()));
    ready(&mut driver);
    let mut tampered = input(GCODE);
    tampered.bytes.push(b'X');
    assert_eq!(driver.stage(&tampered), Err(DriverError::DigestMismatch));
    let hot = driver.stage(&input(b"M104 S300\n"));
    assert!(matches!(hot, Err(DriverError::Refused(r)) if r.starts_with("LimitExceeded")));
    assert_eq!(
        driver.stage(&input(b"G28\nM500\n")),
        Err(DriverError::Refused("SettingsChange: M500".into()))
    );
    assert_eq!(
        driver.stage(&input(b"; nothing\n")),
        Err(DriverError::Refused("EmptyInput".into()))
    );

    let (_, mut driver) = grbl_with(None);
    ready(&mut driver);
    assert_eq!(
        driver.stage(&input(NC)),
        Err(DriverError::Refused("MissingLimits".into()))
    );
    let (_, mut driver) = grbl_with(Some(GrblLimits {
        max_spindle_speed: 500.0,
    }));
    ready(&mut driver);
    let fast = driver.stage(&input(NC));
    assert!(matches!(fast, Err(DriverError::Refused(r)) if r.starts_with("LimitExceeded")));
    assert_eq!(
        driver.stage(&input(b"$130=900\nG0 X1\n")),
        Err(DriverError::Refused("SettingsChange: $130=900".into()))
    );
}

#[test]
fn staging_needs_a_reachable_machine() {
    let (firmware, mut driver) = marlin_with(Some(fdm_limits()));
    ready(&mut driver);
    firmware.unplug();
    wait_until("the link is down", || driver.observe().is_err());
    assert_eq!(driver.stage(&input(GCODE)), Err(DriverError::Unreachable));
}

#[test]
fn marlin_receives_numbered_lines_and_the_attempt_succeeds() {
    let (firmware, mut driver) = marlin();
    assert_eq!(
        driver.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    finished(&mut driver, AttemptState::Succeeded);

    assert_eq!(
        firmware.program(),
        ["M140 S60", "M104 S215", "G28", "G1 X10", "M400"],
        "comments are stripped and the end waits for the moves to finish"
    );
    let received = firmware.received();
    let reset = received.iter().position(|l| l == "M110 N0").unwrap();
    assert_eq!(
        received[reset + 1],
        "N1 M140 S60*{}".replace("{}", &checksum("N1 M140 S60"))
    );
    let observation = driver.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Idle);
    let attempt = observation.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert!((attempt.progress - 1.0).abs() < f64::EPSILON);
}

fn checksum(text: &str) -> String {
    terramold_driver_serial::protocol::marlin::checksum(text).to_string()
}

#[test]
fn a_second_start_of_the_same_attempt_sends_nothing() {
    let (firmware, mut driver) = marlin();
    driver.start(&permit("bracket-1"), "toolpath");
    finished(&mut driver, AttemptState::Succeeded);
    let sent = firmware.program().len();
    assert_eq!(
        driver.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(firmware.program().len(), sent);
}

#[test]
fn an_unknown_input_is_rejected() {
    let (_, mut driver) = marlin();
    assert_eq!(
        driver.start(&permit("bracket-1"), "other"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
}

#[test]
fn a_busy_machine_rejects_another_attempt() {
    let (firmware, mut driver) = marlin();
    firmware.hold(3);
    assert_eq!(
        driver.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    wait_until("the attempt runs", || {
        state(&mut driver) == Some(AttemptState::Running)
    });
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Busy);
    assert_eq!(
        driver.start(&permit("bracket-2"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    // Marlin reports busy while it homes, so a long command is not a lost link.
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(state(&mut driver), Some(AttemptState::Running));
    let progress = driver.observe().unwrap().attempt.unwrap().progress;
    assert!(
        (progress - 0.4).abs() < 1e-9,
        "two of five lines: {progress}"
    );
    firmware.release();
    finished(&mut driver, AttemptState::Succeeded);
}

#[test]
fn a_line_the_firmware_did_not_read_is_sent_again() {
    let (firmware, mut driver) = marlin();
    firmware.corrupt(2);
    driver.start(&permit("bracket-1"), "toolpath");
    finished(&mut driver, AttemptState::Succeeded);
    assert_eq!(
        firmware.program(),
        [
            "M140 S60",
            "M104 S215",
            "M104 S215",
            "G28",
            "G1 X10",
            "M400"
        ]
    );
}

#[test]
fn a_firmware_fault_fails_the_attempt() {
    let (firmware, mut driver) = marlin();
    firmware.fail(3, "Error:Thermal Runaway, system stopped! Heater_ID: 0");
    driver.start(&permit("bracket-1"), "toolpath");
    finished(
        &mut driver,
        AttemptState::Failed {
            reason: "MachineError".into(),
        },
    );
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Error);
    assert_eq!(firmware.program().len(), 3, "nothing is sent after a fault");
    assert_eq!(
        driver.start(&permit("bracket-2"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineNotReady".into()
        }
    );
    // The firmware restarts once someone has dealt with it.
    firmware.say("start");
    wait_until("the fault clears", || {
        driver
            .observe()
            .is_ok_and(|o| o.phase == MachinePhase::Idle)
    });
}

#[test]
fn a_refused_first_line_had_no_effect() {
    let (firmware, mut driver) = grbl();
    firmware.alarm(true);
    wait_until("the alarm shows", || {
        driver
            .observe()
            .is_ok_and(|o| o.phase == MachinePhase::Error)
    });
    firmware.alarm(false);
    wait_until("the alarm clears", || {
        driver
            .observe()
            .is_ok_and(|o| o.phase == MachinePhase::Idle)
    });
    firmware.fail(1, "error:20");
    assert_eq!(
        driver.start(&permit("cut-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineRefused".into()
        }
    );
}

#[test]
fn no_answer_to_the_first_line_is_indeterminate() {
    let (firmware, mut driver) = grbl();
    firmware.drop_reply(1);
    assert_eq!(
        driver.start(&permit("cut-1"), "toolpath"),
        StartOutcome::Indeterminate
    );
    // The line may have run, so the machine is reset once it answers again.
    finished(
        &mut driver,
        AttemptState::Failed {
            reason: "ConnectionLost".into(),
        },
    );
    assert!(firmware.received().contains(&"<reset>".to_owned()));
    assert_eq!(
        driver.start(&permit("cut-1"), "toolpath"),
        StartOutcome::Accepted,
        "the attempt is never started twice"
    );
}

#[test]
fn a_lost_line_fails_the_attempt_and_cools_the_printer_down() {
    let (firmware, mut driver) = marlin();
    firmware.hold(3);
    driver.start(&permit("bracket-1"), "toolpath");
    sent(&firmware, 3);
    firmware.unplug();
    wait_until("the link is down", || driver.observe().is_err());
    assert_eq!(driver.observe(), Err(DriverError::Unreachable));

    firmware.replug();
    finished(
        &mut driver,
        AttemptState::Failed {
            reason: "ConnectionLost".into(),
        },
    );
    let received = firmware.received();
    let tail: Vec<&str> = received.iter().map(String::as_str).collect();
    assert!(
        tail.windows(4)
            .any(|w| w == ["M104 S0", "M140 S0", "M107", "M84"]),
        "{tail:?}"
    );
    assert_eq!(firmware.program().len(), 3);
}

#[test]
fn marlin_pauses_by_holding_back_lines() {
    let (firmware, mut driver) = marlin();
    firmware.hold(2);
    driver.start(&permit("bracket-1"), "toolpath");
    sent(&firmware, 2);
    let attempt = AttemptId::from("bracket-1");
    assert_eq!(
        driver.pause(&AttemptId::from("other")),
        Err(DriverError::Refused("NotCurrentAttempt".into()))
    );
    driver.pause(&attempt).unwrap();
    firmware.release();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(state(&mut driver), Some(AttemptState::Paused));
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Paused);
    assert_eq!(firmware.program().len(), 2, "nothing is sent while paused");

    driver.resume(&attempt).unwrap();
    finished(&mut driver, AttemptState::Succeeded);
}

#[test]
fn marlin_cancels_with_a_quick_stop_and_cools_down() {
    let (firmware, mut driver) = marlin();
    firmware.hold(2);
    driver.start(&permit("bracket-1"), "toolpath");
    sent(&firmware, 2);
    let attempt = AttemptId::from("bracket-1");
    driver.cancel(&attempt).unwrap();
    firmware.release();
    finished(&mut driver, AttemptState::Cancelled);
    let received = firmware.received();
    let tail: Vec<&str> = received
        .iter()
        .rev()
        .take(5)
        .rev()
        .map(String::as_str)
        .collect();
    assert_eq!(tail, COOLDOWN);
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Idle);
    assert_eq!(
        driver.cancel(&attempt),
        Err(DriverError::Refused("NotCurrentAttempt".into()))
    );
}

#[test]
fn grbl_streams_plain_lines_and_waits_for_the_moves() {
    let (firmware, mut driver) = grbl();
    assert_eq!(
        driver.start(&permit("cut-1"), "toolpath"),
        StartOutcome::Accepted
    );
    finished(&mut driver, AttemptState::Succeeded);
    assert_eq!(
        firmware.program(),
        ["G21", "M3 S800", "G1 X10 F300", "M5", "G4 P0.01"]
    );
}

#[test]
fn grbl_holds_resumes_and_resets_in_real_time() {
    let (firmware, mut driver) = grbl();
    firmware.hold(2);
    driver.start(&permit("cut-1"), "toolpath");
    sent(&firmware, 2);
    let attempt = AttemptId::from("cut-1");
    driver.pause(&attempt).unwrap();
    assert!(firmware.received().contains(&"!".to_owned()));
    firmware.release();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(state(&mut driver), Some(AttemptState::Paused));
    driver.resume(&attempt).unwrap();
    assert!(firmware.received().contains(&"~".to_owned()));

    let (firmware, mut driver) = grbl();
    firmware.hold(2);
    driver.start(&permit("cut-1"), "toolpath");
    sent(&firmware, 2);
    driver.cancel(&attempt).unwrap();
    finished(&mut driver, AttemptState::Cancelled);
    assert!(firmware.received().contains(&"<reset>".to_owned()));
    assert_eq!(firmware.program().len(), 2);
}

#[test]
fn a_grbl_error_stops_the_machine_and_fails_the_attempt() {
    let (firmware, mut driver) = grbl();
    firmware.fail(3, "error:33");
    driver.start(&permit("cut-1"), "toolpath");
    finished(
        &mut driver,
        AttemptState::Failed {
            reason: "MachineError".into(),
        },
    );
    assert!(firmware.received().contains(&"<reset>".to_owned()));
    assert_eq!(firmware.program().len(), 3);
}

#[allow(dead_code)]
fn port_is_send(port: FakePort) -> impl Send {
    port
}
