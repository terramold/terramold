//! The Moonraker driver against a fake Moonraker.

mod common;

use common::{Failure, FakeMoonraker};
use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_moonraker::{
    MoonrakerConfig, MoonrakerDriver, attempt_file, attempt_from_file,
};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";
const START: &str = "/printer/print/start";

fn driver() -> MoonrakerDriver<FakeMoonraker> {
    MoonrakerDriver::new(
        FakeMoonraker::new(),
        MoonrakerConfig {
            fdm_limits: Some(FdmLimits {
                max_nozzle_temperature: 260.0,
                max_bed_temperature: 100.0,
            }),
        },
    )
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

fn staged() -> MoonrakerDriver<FakeMoonraker> {
    let mut d = driver();
    d.stage(&input(GCODE)).unwrap();
    d
}

#[test]
fn describes_a_controlled_onboard_driver_with_confirmed_idempotent_starts() {
    let description = driver().describe();
    assert_eq!(description.driver_type, "moonraker");
    assert_eq!(description.integration, Integration::Controlled);
    assert_eq!(description.execution, Execution::Onboard);
    assert_eq!(description.start_confirmation, StartConfirmation::Confirmed);
    assert!(description.idempotent_start);
}

#[test]
fn an_idle_printer_is_idle_with_no_attempt() {
    let observation = driver().observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Idle);
    assert_eq!(observation.attempt, None);
}

#[test]
fn an_unreachable_printer_cannot_be_observed() {
    let mut d = driver();
    d.transport_mut().reachable = false;
    assert_eq!(d.observe().unwrap_err(), DriverError::Unreachable);
}

#[test]
fn klipper_in_shutdown_is_an_error() {
    let mut d = driver();
    d.transport_mut().klippy = "shutdown".into();
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Error);
    d.transport_mut().klippy = "startup".into();
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Unknown);
}

#[test]
fn staging_uploads_the_input_and_reads_it_back() {
    let d = staged();
    let path = format!(
        "terramold/staged/{}.gcode",
        digest::sha256(GCODE).trim_start_matches("sha256:")
    );
    assert_eq!(d.transport().files.get(&path).unwrap(), GCODE);
    assert_eq!(
        d.transport().count(&format!("/server/files/gcodes/{path}")),
        1
    );
}

#[test]
fn staging_refuses_bytes_that_do_not_match_the_digest() {
    let mut d = driver();
    let mut bad = input(GCODE);
    bad.bytes.push(b'x');
    assert_eq!(d.stage(&bad).unwrap_err(), DriverError::DigestMismatch);
    assert!(d.transport().files.is_empty(), "nothing is uploaded");
}

#[test]
fn staging_detects_a_file_that_was_corrupted_on_the_way() {
    let mut d = driver();
    d.transport_mut().corrupt_next_upload = true;
    assert_eq!(
        d.stage(&input(GCODE)).unwrap_err(),
        DriverError::DigestMismatch
    );
}

#[test]
fn staging_enforces_the_safety_limits_again() {
    let mut d = driver();
    let hot = b"M109 S300\nG28\n";
    let err = d.stage(&input(hot)).unwrap_err();
    assert!(
        matches!(err, DriverError::Refused(ref r) if r.contains("LimitExceeded")),
        "{err:?}"
    );
    assert!(d.transport().files.is_empty());
}

#[test]
fn staging_without_limits_is_refused() {
    let mut d = MoonrakerDriver::new(FakeMoonraker::new(), MoonrakerConfig { fdm_limits: None });
    assert!(matches!(
        d.stage(&input(GCODE)),
        Err(DriverError::Refused(_))
    ));
}

#[test]
fn a_start_prints_a_file_named_after_the_attempt() {
    let mut d = staged();
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    let file = attempt_file(&AttemptId::from("bracket-1"));
    assert_eq!(d.transport().filename, file);
    assert_eq!(d.transport().files.get(&file).unwrap(), GCODE);

    d.transport_mut().progress = 0.25;
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Busy);
    let attempt = observation.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert_eq!(attempt.progress, 0.25);
}

#[test]
fn a_second_start_of_the_same_attempt_is_not_sent_again() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().finish("complete");
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(d.transport().count(START), 1);
}

#[test]
fn a_restarted_driver_recognises_an_attempt_already_on_the_printer() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    let fake = std::mem::take(d.transport_mut());
    let mut fresh = MoonrakerDriver::new(fake, MoonrakerConfig { fdm_limits: None });
    let attempt = fresh.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert_eq!(
        fresh.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(fresh.transport().count(START), 1);
}

#[test]
fn a_busy_printer_rejects_the_start_without_sending_it() {
    let mut d = staged();
    d.transport_mut().local_print("someone-else.gcode");
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert_eq!(d.transport().count(START), 0);
}

#[test]
fn a_print_started_at_the_printer_is_busy_with_no_attempt_of_ours() {
    let mut d = driver();
    d.transport_mut().local_print("benchy.gcode");
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Busy);
    assert_eq!(observation.attempt, None);
}

#[test]
fn an_input_that_was_never_staged_is_rejected() {
    let mut d = driver();
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
}

#[test]
fn a_start_that_never_reached_the_printer_is_rejected() {
    let mut d = staged();
    d.transport_mut().fail(START, Failure::NotDelivered);
    assert!(matches!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected { .. }
    ));
}

#[test]
fn a_start_the_printer_refused_is_rejected() {
    let mut d = staged();
    d.transport_mut().fail(START, Failure::Status(400));
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineRefused".into()
        }
    );
}

#[test]
fn a_start_with_no_answer_is_indeterminate() {
    for failure in [
        Failure::NoAnswerButApplied,
        Failure::NoAnswerNotApplied,
        Failure::Status(502),
    ] {
        let mut d = staged();
        d.transport_mut().fail(START, failure.clone());
        assert_eq!(
            d.start(&permit("bracket-1"), "toolpath"),
            StartOutcome::Indeterminate,
            "{failure:?}"
        );
    }
}

#[test]
fn an_indeterminate_start_that_did_run_is_found_by_the_next_observation() {
    let mut d = staged();
    d.transport_mut().fail(START, Failure::NoAnswerButApplied);
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Indeterminate
    );
    let attempt = d.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert_eq!(attempt.state, AttemptState::Running);
}

#[test]
fn reports_how_an_attempt_ended() {
    for (state, expected) in [
        ("complete", AttemptState::Succeeded),
        ("cancelled", AttemptState::Cancelled),
        (
            "error",
            AttemptState::Failed {
                reason: "MachineError".into(),
            },
        ),
    ] {
        let mut d = staged();
        d.start(&permit("bracket-1"), "toolpath");
        d.transport_mut().finish(state);
        let observation = d.observe().unwrap();
        assert_eq!(observation.attempt.unwrap().state, expected, "{state}");
        let phase = if state == "error" {
            MachinePhase::Error
        } else {
            MachinePhase::Idle
        };
        assert_eq!(observation.phase, phase, "{state}");
    }
}

#[test]
fn pause_resume_and_cancel_act_only_on_the_current_attempt() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    let current = AttemptId::from("bracket-1");
    let other = AttemptId::from("other-1");

    assert!(matches!(d.pause(&other), Err(DriverError::Refused(_))));
    d.pause(&current).unwrap();
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Paused);
    d.resume(&current).unwrap();
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Busy);
    assert!(matches!(d.cancel(&other), Err(DriverError::Refused(_))));
    d.cancel(&current).unwrap();
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
}

#[test]
fn attempt_ids_survive_the_trip_through_a_file_name() {
    for id in ["bracket-1", "a/b c?-2", "ünïcode-3", "~tilde-4"] {
        let id = AttemptId::from(id);
        let file = attempt_file(&id);
        assert!(file.starts_with("terramold/attempts/"), "{file}");
        assert!(file.ends_with(".gcode"));
        let name = file.trim_start_matches("terramold/attempts/");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-~".contains(c)),
            "{file}"
        );
        assert_eq!(attempt_from_file(&file), Some(id));
    }
    assert_eq!(attempt_from_file("benchy.gcode"), None);
    assert_eq!(attempt_from_file("terramold/attempts/bad~zz.gcode"), None);
}
