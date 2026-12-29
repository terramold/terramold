//! The RepRapFirmware driver against an in-memory firmware.

mod common;

use common::FakeDuet;
use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, Operation, StagedInput, StartConfirmation,
    StartOutcome,
};
use terramold_driver_duet::{DuetConfig, DuetDriver, attempt_path};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"M104 S210\nM140 S60\nG28\nG1 X10 Y10\n";

fn input(bytes: &[u8]) -> StagedInput {
    StagedInput {
        name: "part".into(),
        digest: digest::sha256(bytes),
        bytes: bytes.to_vec(),
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/duet".into(),
        job: "bracket".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "bracket",
        "duet",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

fn config() -> DuetConfig {
    DuetConfig {
        fdm_limits: Some(FdmLimits {
            max_nozzle_temperature: 260.0,
            max_bed_temperature: 100.0,
        }),
        password: None,
    }
}

fn staged(fake: FakeDuet) -> DuetDriver<FakeDuet> {
    let mut driver = DuetDriver::new(fake, config());
    driver.stage(&input(GCODE)).unwrap();
    driver
}

#[test]
fn describes_a_controlled_printer_that_runs_files_on_board() {
    let d = DuetDriver::new(FakeDuet::new(), config()).describe();
    assert_eq!(d.driver_type, "duet");
    assert_eq!(d.integration, Integration::Controlled);
    assert_eq!(d.execution, Execution::Onboard);
    assert_eq!(d.start_confirmation, StartConfirmation::Confirmed);
    assert!(d.idempotent_start);
    assert!(d.operations.contains(&Operation::Cancel));
}

#[test]
fn an_idle_board_is_idle_with_no_attempt() {
    let mut driver = DuetDriver::new(FakeDuet::new(), config());
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert!(seen.attempt.is_none());
}

#[test]
fn a_board_with_a_password_is_connected_first() {
    let mut cfg = config();
    cfg.password = Some("secret".into());
    let mut driver = DuetDriver::new(FakeDuet::with_password("secret"), cfg);
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Idle);
    assert!(
        driver
            .transport()
            .requests
            .iter()
            .any(|r| r.starts_with("/rr_connect?password=secret"))
    );
}

#[test]
fn a_wrong_password_is_refused_not_retried_forever() {
    let mut cfg = config();
    cfg.password = Some("wrong".into());
    let mut driver = DuetDriver::new(FakeDuet::with_password("secret"), cfg);
    assert!(matches!(driver.observe(), Err(DriverError::Refused(_))));
    let connects = driver
        .transport()
        .requests
        .iter()
        .filter(|r| r.starts_with("/rr_connect"))
        .count();
    assert_eq!(connects, 1);
}

#[test]
fn inputs_beyond_the_limits_or_without_limits_are_refused() {
    let mut driver = DuetDriver::new(FakeDuet::new(), config());
    let hot = input(b"M104 S300\n");
    assert!(
        matches!(driver.stage(&hot), Err(DriverError::Refused(r)) if r.starts_with("LimitExceeded"))
    );

    let mut bare = DuetDriver::new(
        FakeDuet::new(),
        DuetConfig {
            fdm_limits: None,
            password: None,
        },
    );
    assert_eq!(
        bare.stage(&input(GCODE)),
        Err(DriverError::Refused("MissingLimits".into()))
    );
    let mut wrong = input(GCODE);
    wrong.digest = digest::sha256(b"other");
    assert_eq!(driver.stage(&wrong), Err(DriverError::DigestMismatch));
}

#[test]
fn a_start_uploads_the_attempt_file_checks_it_and_prints_it() {
    let mut driver = staged(FakeDuet::new());
    assert_eq!(driver.start(&permit("a/1"), "part"), StartOutcome::Accepted);
    let path = attempt_path(&AttemptId::from("a/1"));
    assert_eq!(path, "0:/gcodes/terramold/attempts/a~2F1.gcode");
    let fake = driver.transport();
    assert_eq!(fake.files.get(&path).map(Vec::as_slice), Some(GCODE));
    assert!(
        fake.requests
            .iter()
            .any(|r| r.starts_with("/rr_download?name="))
    );
    assert_eq!(fake.gcodes, vec![format!("M32 \"{path}\"")]);

    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("a/1"));
    assert_eq!(attempt.state, AttemptState::Running);
}

#[test]
fn progress_follows_the_position_in_the_file() {
    let mut driver = staged(FakeDuet::new());
    driver.start(&permit("a1"), "part");
    driver.transport_mut().position = (GCODE.len() / 2) as u64;
    let progress = driver.observe().unwrap().attempt.unwrap().progress;
    assert!((progress - 0.5).abs() < 0.05, "{progress}");
}

#[test]
fn a_second_start_of_the_same_attempt_prints_nothing_more() {
    let mut driver = staged(FakeDuet::new());
    driver.start(&permit("a1"), "part");
    assert_eq!(driver.start(&permit("a1"), "part"), StartOutcome::Accepted);
    assert_eq!(driver.transport().gcodes.len(), 1);
}

#[test]
fn after_a_restart_the_running_attempt_is_recognised_and_not_started_again() {
    let mut first = staged(FakeDuet::new());
    first.start(&permit("a1"), "part");
    let fake = std::mem::take(first.transport_mut());
    let mut second = staged(fake);
    assert_eq!(second.start(&permit("a1"), "part"), StartOutcome::Accepted);
    assert_eq!(second.transport().gcodes.len(), 1);
}

#[test]
fn a_busy_board_rejects_another_attempt() {
    let mut fake = FakeDuet::new();
    fake.status = "processing".into();
    fake.file = Some("0:/gcodes/someone-else.gcode".into());
    let mut driver = staged(fake);
    assert_eq!(
        driver.start(&permit("a1"), "part"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    // A print Terramold did not start is not reported as an attempt.
    assert!(driver.observe().unwrap().attempt.is_none());
}

#[test]
fn a_damaged_upload_is_never_printed() {
    let mut fake = FakeDuet::new();
    fake.corrupt_next_upload = true;
    let mut driver = staged(fake);
    assert_eq!(
        driver.start(&permit("a1"), "part"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
    assert!(driver.transport().gcodes.is_empty());
}

#[test]
fn an_unreachable_board_rejects_the_start() {
    let mut fake = FakeDuet::new();
    fake.reachable = false;
    let mut driver = DuetDriver::new(fake, config());
    driver.transport_mut().reachable = true;
    driver.stage(&input(GCODE)).unwrap();
    driver.transport_mut().reachable = false;
    assert_eq!(
        driver.start(&permit("a1"), "part"),
        StartOutcome::Rejected {
            reason: "Unreachable".into()
        }
    );
}

#[test]
fn a_finished_print_is_reported_as_succeeded() {
    let mut driver = staged(FakeDuet::new());
    driver.start(&permit("a1"), "part");
    driver.transport_mut().finish(false);
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Succeeded);
    assert_eq!(attempt.progress, 1.0);
}

#[test]
fn pause_resume_and_cancel_drive_the_attempt() {
    let mut driver = staged(FakeDuet::new());
    driver.start(&permit("a1"), "part");
    let id = AttemptId::from("a1");
    driver.pause(&id).unwrap();
    assert_eq!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Paused
    );
    driver.resume(&id).unwrap();
    assert_eq!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Running
    );
    driver.cancel(&id).unwrap();
    assert_eq!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
    assert_eq!(
        driver.pause(&AttemptId::from("other")),
        Err(DriverError::Refused("NotCurrentAttempt".into()))
    );
}

#[test]
fn an_aborted_print_failed() {
    let mut driver = staged(FakeDuet::new());
    driver.start(&permit("a1"), "part");
    let fake = driver.transport_mut();
    fake.finish(false);
    fake.last_aborted = true;
    assert!(matches!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Failed { .. }
    ));
}

#[test]
fn a_halted_board_is_in_error() {
    let mut fake = FakeDuet::new();
    fake.status = "halted".into();
    let mut driver = DuetDriver::new(fake, config());
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Error);
}

#[test]
fn the_upload_checksum_is_the_usual_crc32() {
    assert_eq!(terramold_driver_duet::crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(
        terramold_driver_duet::encode("M32 \"0:/a b\""),
        "M32%20%220%3A%2Fa%20b%22"
    );
}
