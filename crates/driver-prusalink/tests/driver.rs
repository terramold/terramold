//! The PrusaLink driver against a fake PrusaLink.

mod common;

use common::{Failure, FakePrusaLink, Naming};
use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::attempt_file;
use terramold_driver_prusalink::{PrusaLinkConfig, PrusaLinkDriver};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";

fn config() -> PrusaLinkConfig {
    PrusaLinkConfig {
        fdm_limits: Some(FdmLimits {
            max_nozzle_temperature: 290.0,
            max_bed_temperature: 120.0,
        }),
        ..PrusaLinkConfig::default()
    }
}

fn driver() -> PrusaLinkDriver<FakePrusaLink> {
    PrusaLinkDriver::new(FakePrusaLink::new(), config())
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
        holder: "agent/mk4".into(),
        job: "bracket".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "bracket",
        "mk4",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

fn file(attempt: &str) -> String {
    attempt_file(&AttemptId::from(attempt))
}

fn start_route(attempt: &str) -> String {
    format!("POST /api/v1/files/usb/{}", file(attempt))
}

fn staged() -> PrusaLinkDriver<FakePrusaLink> {
    let mut d = driver();
    d.stage(&input(GCODE)).unwrap();
    d
}

#[test]
fn describes_a_controlled_onboard_driver() {
    let description = driver().describe();
    assert_eq!(description.driver_type, "prusalink");
    assert_eq!(description.integration, Integration::Controlled);
    assert_eq!(description.execution, Execution::Onboard);
    assert_eq!(description.start_confirmation, StartConfirmation::Confirmed);
    assert!(description.idempotent_start);
}

#[test]
fn maps_printer_states_to_machine_phases() {
    for (state, phase) in [
        ("IDLE", MachinePhase::Idle),
        ("READY", MachinePhase::Idle),
        ("FINISHED", MachinePhase::Idle),
        ("STOPPED", MachinePhase::Idle),
        ("BUSY", MachinePhase::Busy),
        ("PRINTING", MachinePhase::Busy),
        ("PAUSED", MachinePhase::Paused),
        ("ATTENTION", MachinePhase::Error),
        ("ERROR", MachinePhase::Error),
        ("SOMETHING_NEW", MachinePhase::Unknown),
    ] {
        let mut d = driver();
        d.transport_mut().printer = state.into();
        assert_eq!(d.observe().unwrap().phase, phase, "{state}");
    }
}

#[test]
fn an_unreachable_printer_cannot_be_observed() {
    let mut d = driver();
    d.transport_mut().reachable = false;
    assert_eq!(d.observe().unwrap_err(), DriverError::Unreachable);
}

#[test]
fn staging_checks_the_input_without_uploading_it() {
    let mut d = driver();
    let mut bad = input(GCODE);
    bad.bytes.push(b'x');
    assert_eq!(d.stage(&bad).unwrap_err(), DriverError::DigestMismatch);
    let err = d.stage(&input(b"M104 S320\n")).unwrap_err();
    assert!(
        matches!(err, DriverError::Refused(ref r) if r.contains("LimitExceeded")),
        "{err:?}"
    );
    d.stage(&input(GCODE)).unwrap();
    assert!(d.transport().files.is_empty());

    let mut none = PrusaLinkDriver::new(FakePrusaLink::new(), PrusaLinkConfig::default());
    assert!(matches!(
        none.stage(&input(GCODE)),
        Err(DriverError::Refused(_))
    ));
}

#[test]
fn a_start_uploads_checks_and_prints_a_file_named_after_the_attempt() {
    let mut d = staged();
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(d.transport().files.get(&file("bracket-1")).unwrap(), GCODE);
    assert_eq!(
        d.transport()
            .count(&format!("GET /usb/{}", file("bracket-1"))),
        1
    );
    assert_eq!(d.transport().count(&start_route("bracket-1")), 1);

    d.transport_mut().progress = 25.0;
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Busy);
    let attempt = observation.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.25).abs() < 1e-9);
}

#[test]
fn recognises_the_attempt_when_the_printer_reports_short_names() {
    let mut d = staged();
    d.transport_mut().naming = Naming::ShortNames;
    d.start(&permit("bracket-1"), "toolpath");
    let attempt = d.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("bracket-1"));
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
    assert_eq!(d.transport().count(&start_route("bracket-1")), 0);
}

#[test]
fn a_second_start_of_the_same_attempt_is_not_sent_again() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().end("FINISHED");
    assert_eq!(
        d.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(d.transport().count(&start_route("bracket-1")), 1);
}

#[test]
fn a_restarted_driver_recognises_the_current_attempt() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    let fake = std::mem::take(d.transport_mut());
    let mut fresh = PrusaLinkDriver::new(fake, config());
    fresh.stage(&input(GCODE)).unwrap();
    assert_eq!(
        fresh.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(fresh.transport().count(&start_route("bracket-1")), 1);
}

#[test]
fn an_attempt_whose_file_is_already_on_the_printer_is_never_sent_again() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.transport_mut().end("FINISHED");
    d.transport_mut().local_print("benchy.gcode");
    d.transport_mut().end("FINISHED");
    let fake = std::mem::take(d.transport_mut());
    let mut fresh = PrusaLinkDriver::new(fake, config());
    fresh.stage(&input(GCODE)).unwrap();
    // PrusaLink keeps no print history, so whether it ran cannot be told.
    assert_eq!(
        fresh.start(&permit("bracket-1"), "toolpath"),
        StartOutcome::Indeterminate
    );
    assert_eq!(fresh.transport().count(&start_route("bracket-1")), 1);
}

#[test]
fn a_busy_or_faulted_printer_rejects_the_start_without_uploading() {
    for (state, reason) in [
        ("PRINTING", "MachineBusy"),
        ("PAUSED", "MachineBusy"),
        ("BUSY", "MachineBusy"),
        ("ERROR", "MachineNotReady"),
        ("ATTENTION", "MachineNotReady"),
    ] {
        let mut d = staged();
        d.transport_mut().printer = state.into();
        assert_eq!(
            d.start(&permit("bracket-1"), "toolpath"),
            StartOutcome::Rejected {
                reason: reason.into()
            },
            "{state}"
        );
        assert!(d.transport().files.is_empty(), "{state}");
    }
}

#[test]
fn a_print_started_on_the_printer_is_busy_with_no_attempt_of_ours() {
    let mut d = driver();
    d.transport_mut().local_print("benchy.gcode");
    let observation = d.observe().unwrap();
    assert_eq!(observation.phase, MachinePhase::Busy);
    assert_eq!(observation.attempt, None);
}

#[test]
fn start_failures_are_rejected_or_indeterminate() {
    for (failure, outcome) in [
        (
            Failure::NotDelivered,
            StartOutcome::Rejected {
                reason: "Unreachable".into(),
            },
        ),
        (
            Failure::Status(409),
            StartOutcome::Rejected {
                reason: "MachineRefused".into(),
            },
        ),
        (Failure::NoAnswerButApplied, StartOutcome::Indeterminate),
        (Failure::NoAnswerNotApplied, StartOutcome::Indeterminate),
        (Failure::Status(500), StartOutcome::Indeterminate),
    ] {
        let mut d = staged();
        d.transport_mut()
            .fail(&start_route("bracket-1"), failure.clone());
        assert_eq!(
            d.start(&permit("bracket-1"), "toolpath"),
            outcome,
            "{failure:?}"
        );
    }
}

#[test]
fn reports_how_an_attempt_ended() {
    for (state, expected, phase) in [
        ("FINISHED", AttemptState::Succeeded, MachinePhase::Idle),
        ("STOPPED", AttemptState::Cancelled, MachinePhase::Idle),
        (
            "ERROR",
            AttemptState::Failed {
                reason: "MachineError".into(),
            },
            MachinePhase::Error,
        ),
    ] {
        let mut d = staged();
        d.start(&permit("bracket-1"), "toolpath");
        d.transport_mut().end(state);
        let observation = d.observe().unwrap();
        assert_eq!(observation.phase, phase, "{state}");
        assert_eq!(observation.attempt.unwrap().state, expected, "{state}");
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
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Paused
    );
    d.resume(&current).unwrap();
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Running
    );
    assert!(matches!(d.cancel(&other), Err(DriverError::Refused(_))));
    d.cancel(&current).unwrap();
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
}

#[test]
fn a_printer_that_wants_a_person_says_so_with_its_pause() {
    let mut d = staged();
    d.start(&permit("bracket-1"), "toolpath");
    d.pause(&AttemptId::from("bracket-1")).unwrap();
    let attempt = d.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.pause_reason, None, "a pause someone asked for");

    let fake = d.transport_mut();
    fake.printer = "ATTENTION".into();
    fake.job.as_mut().unwrap().2 = "PAUSED".into();
    let attempt = d.observe().unwrap().attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Paused);
    assert_eq!(attempt.pause_reason.as_deref(), Some("MachineAttention"));
}
