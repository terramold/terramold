//! The OctoPrint driver against a fake OctoPrint.

mod common;

use common::{Failure, FakeOctoPrint};
use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::attempt_file;
use terramold_driver_octoprint::{OctoPrintConfig, OctoPrintDriver};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";
const UPLOAD: &str = "POST /api/files/local";

fn limits() -> FdmLimits {
    FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    }
}

fn driver() -> OctoPrintDriver<FakeOctoPrint> {
    OctoPrintDriver::new(
        FakeOctoPrint::new(),
        OctoPrintConfig {
            fdm_limits: Some(limits()),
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

fn select_route(attempt: &str) -> String {
    format!(
        "POST /api/files/local/{}",
        attempt_file(&AttemptId::from(attempt))
    )
}

fn staged() -> OctoPrintDriver<FakeOctoPrint> {
    let mut d = driver();
    d.stage(&input(GCODE)).unwrap();
    d
}

#[test]
fn describes_a_controlled_driver_whose_host_streams_the_input() {
    let description = driver().describe();
    assert_eq!(description.driver_type, "octoprint");
    assert_eq!(description.integration, Integration::Controlled);
    assert_eq!(description.execution, Execution::Streamed);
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
fn a_host_or_printer_that_cannot_be_reached_is_unreachable() {
    let mut d = driver();
    d.transport_mut().connected = false;
    assert_eq!(d.observe().unwrap_err(), DriverError::Unreachable);
    d.transport_mut().reachable = false;
    assert_eq!(d.observe().unwrap_err(), DriverError::Unreachable);
}

#[test]
fn staging_checks_the_input_and_that_the_host_answers() {
    let mut d = driver();
    let mut bad = input(GCODE);
    bad.bytes.push(b'x');
    assert_eq!(d.stage(&bad).unwrap_err(), DriverError::DigestMismatch);

    let hot = b"M109 S300\nG28\n";
    let err = d.stage(&input(hot)).unwrap_err();
    assert!(
        matches!(err, DriverError::Refused(ref r) if r.contains("LimitExceeded")),
        "{err:?}"
    );

    d.transport_mut().reachable = false;
    assert_eq!(
        d.stage(&input(GCODE)).unwrap_err(),
        DriverError::Unreachable
    );
    assert!(
        d.transport().files.is_empty(),
        "nothing is uploaded before the start"
    );
}

#[test]
fn staging_without_limits_is_refused() {
    let mut d = OctoPrintDriver::new(FakeOctoPrint::new(), OctoPrintConfig { fdm_limits: None });
    assert!(matches!(
        d.stage(&input(GCODE)),
        Err(DriverError::Refused(_))
    ));
}

#[test]
fn a_start_uploads_a_file_named_after_the_attempt_checks_it_and_prints_it() {
    let mut d = staged();
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    let file = attempt_file(&AttemptId::from("bracket-1"));
    assert_eq!(d.transport().files.get(&file).unwrap(), GCODE);
    assert_eq!(
        d.transport()
            .count(&format!("GET /downloads/files/local/{file}")),
        1
    );
    assert_eq!(d.transport().job.as_deref(), Some(file.as_str()));

    d.transport_mut().completion = Some(40.0);
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Busy);
    let attempt = observation.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.4).abs() < 1e-9);
}

#[test]
fn a_file_corrupted_on_the_way_is_never_printed() {
    let mut d = staged();
    d.transport_mut().corrupt_next_upload = true;
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
    assert_eq!(d.transport().count(&select_route("bracket-1")), 0);
}

#[test]
fn a_second_start_of_the_same_attempt_is_not_sent_again() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().finish(true);
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(d.transport().count(&select_route("bracket-1")), 1);
}

#[test]
fn a_restarted_driver_recognises_an_attempt_already_on_the_printer() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    let fake = std::mem::take(d.transport_mut());
    let mut fresh = OctoPrintDriver::new(
        fake,
        OctoPrintConfig {
            fdm_limits: Some(limits()),
        },
    );
    fresh.stage(&input(GCODE)).unwrap();
    let attempt = fresh.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert_eq!(
        fresh.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(fresh.transport().count(&select_route("bracket-1")), 1);
}

#[test]
fn an_attempt_that_already_ran_is_never_printed_again() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().finish(true);
    d.transport_mut().job = Some("benchy.gcode".into());
    let fake = std::mem::take(d.transport_mut());
    let mut fresh = OctoPrintDriver::new(
        fake,
        OctoPrintConfig {
            fdm_limits: Some(limits()),
        },
    );
    fresh.stage(&input(GCODE)).unwrap();
    assert_eq!(
        fresh.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(fresh.transport().count(&select_route("bracket-1")), 1);
}

#[test]
fn a_busy_printer_rejects_the_start_without_uploading() {
    let mut d = staged();
    d.transport_mut().local_print("someone-else.gcode");
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert_eq!(d.transport().count(UPLOAD), 0);
}

#[test]
fn a_printer_in_error_rejects_the_start() {
    let mut d = staged();
    d.transport_mut().error = true;
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineNotReady".into()
        }
    );
}

#[test]
fn a_print_started_elsewhere_is_busy_with_no_attempt_of_ours() {
    let mut d = driver();
    d.transport_mut().local_print("benchy.gcode");
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Busy);
    assert_eq!(observation.attempt, None);
}

#[test]
fn an_input_that_was_never_staged_is_rejected() {
    assert_eq!(
        driver().start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
}

#[test]
fn a_select_that_never_arrived_or_was_refused_is_rejected() {
    for (failure, reason) in [
        (Failure::NotDelivered, "Unreachable"),
        (Failure::Status(409), "MachineRefused"),
    ] {
        let mut d = staged();
        d.transport_mut().fail(&select_route("bracket-1"), failure);
        assert_eq!(
            d.start(&permit("bracket-1"), "toolpath"),
            StartOutcome::Rejected {
                reason: reason.into()
            }
        );
    }
}

#[test]
fn a_select_without_an_answer_is_indeterminate() {
    for failure in [
        Failure::NoAnswerButApplied,
        Failure::NoAnswerNotApplied,
        Failure::Status(500),
    ] {
        let mut d = staged();
        d.transport_mut()
            .fail(&select_route("bracket-1"), failure.clone());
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
    d.transport_mut()
        .fail(&select_route("bracket-1"), Failure::NoAnswerButApplied);
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Indeterminate
    );
    let attempt = d.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Running);
}

#[test]
fn reports_how_an_attempt_ended_from_the_file_history() {
    for key in ["prints", "print"] {
        let mut d = staged();
        d.transport_mut().history_key = key;
        d.start(&permit("bracket-1"), "toolpath");
        d.transport_mut().finish(true);
        let observation = d.observe().unwrap();
        assert_eq!(observation.phase, MachinePhase::Idle);
        let attempt = observation.attempt.unwrap();
        assert_eq!(attempt.state, AttemptState::Succeeded, "{key}");
        assert_eq!(attempt.progress, 1.0);
    }

    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().finish(false);
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Failed {
            reason: "PrintFailed".into()
        }
    );
}

#[test]
fn a_printer_fault_fails_the_attempt() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().fault();
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Error);
    assert_eq!(
        observation.attempt.unwrap().state,
        AttemptState::Failed {
            reason: "MachineError".into()
        }
    );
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
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Paused
    );
    d.resume(&current).unwrap();
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Busy);
    assert!(matches!(d.cancel(&other), Err(DriverError::Refused(_))));
    d.cancel(&current).unwrap();
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
}
