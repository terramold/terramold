//! The simulated machine behaves like a well-behaved onboard printer and
//! reproduces scripted faults deterministically.

use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, Operation, StagedInput, StartConfirmation,
    StartOutcome,
};
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

const GCODE: &[u8] = b"G28\nG1 X10\n";

fn input() -> StagedInput {
    StagedInput {
        name: "toolpath".into(),
        digest: digest::sha256(GCODE),
        bytes: GCODE.to_vec(),
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/test".into(),
        job: "job".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "job",
        "sim",
        &[],
        &Conditions::default(),
        attempt.into(),
    )
    .unwrap()
}

fn machine(faults: Vec<Fault>) -> SimulatedMachine {
    let mut sim = SimulatedMachine::new(SimConfig {
        attempt_duration: 100.0,
        faults,
    });
    sim.stage(&input()).unwrap();
    sim
}

fn attempt_state(sim: &mut SimulatedMachine) -> Option<AttemptState> {
    sim.observe().unwrap().attempt.map(|a| a.state)
}

#[test]
fn describes_itself_as_a_controlled_onboard_machine() {
    let d = SimulatedMachine::new(SimConfig::default()).describe();
    assert_eq!(d.driver_type, "simulator");
    assert_eq!(d.integration, Integration::Controlled);
    assert_eq!(d.execution, Execution::Onboard);
    assert_eq!(d.start_confirmation, StartConfirmation::Confirmed);
    assert!(d.idempotent_start);
    for op in [
        Operation::Observe,
        Operation::Stage,
        Operation::Start,
        Operation::Cancel,
    ] {
        assert!(d.operations.contains(&op), "{op:?}");
    }
}

#[test]
fn completes_an_attempt_after_its_duration() {
    let mut sim = machine(vec![]);
    assert_eq!(sim.observe().unwrap().phase, MachinePhase::Idle);
    assert_eq!(
        sim.start(&permit("a-1"), "toolpath"),
        StartOutcome::Accepted
    );
    sim.advance(40.0);
    let obs = sim.observe().unwrap();
    assert_eq!(obs.phase, MachinePhase::Busy);
    let attempt = obs.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("a-1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.4).abs() < 1e-9);
    sim.advance(60.0);
    assert_eq!(attempt_state(&mut sim), Some(AttemptState::Succeeded));
    assert_eq!(sim.observe().unwrap().phase, MachinePhase::Idle);
}

#[test]
fn start_is_idempotent_per_attempt_id() {
    let mut sim = machine(vec![]);
    assert_eq!(
        sim.start(&permit("a-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(
        sim.start(&permit("a-1"), "toolpath"),
        StartOutcome::Accepted
    );
    assert_eq!(sim.physical_starts(), 1);
}

#[test]
fn rejects_another_attempt_while_busy() {
    let mut sim = machine(vec![]);
    sim.start(&permit("a-1"), "toolpath");
    assert_eq!(
        sim.start(&permit("a-2"), "toolpath"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert_eq!(sim.physical_starts(), 1);
}

#[test]
fn rejects_an_input_that_was_not_staged() {
    let mut sim = SimulatedMachine::new(SimConfig::default());
    assert_eq!(
        sim.start(&permit("a-1"), "toolpath"),
        StartOutcome::Rejected {
            reason: "InputRejected".into()
        }
    );
}

#[test]
fn refuses_to_stage_an_input_whose_digest_does_not_match() {
    let mut sim = SimulatedMachine::new(SimConfig::default());
    let mut bad = input();
    bad.bytes.push(b'X');
    assert_eq!(sim.stage(&bad), Err(DriverError::DigestMismatch));
}

#[test]
fn reproduces_a_scripted_failure() {
    let mut sim = machine(vec![Fault::FailAttempt {
        start: 1,
        at_fraction: 0.3,
        reason: "AdhesionFailure".into(),
    }]);
    sim.start(&permit("a-1"), "toolpath");
    sim.advance(20.0);
    assert_eq!(attempt_state(&mut sim), Some(AttemptState::Running));
    sim.advance(20.0);
    assert_eq!(
        attempt_state(&mut sim),
        Some(AttemptState::Failed {
            reason: "AdhesionFailure".into()
        })
    );
}

#[test]
fn faults_apply_only_to_the_scripted_start() {
    let mut sim = machine(vec![Fault::FailAttempt {
        start: 2,
        at_fraction: 0.5,
        reason: "AdhesionFailure".into(),
    }]);
    sim.start(&permit("a-1"), "toolpath");
    sim.advance(100.0);
    assert_eq!(attempt_state(&mut sim), Some(AttemptState::Succeeded));
}

#[test]
fn loses_contact_on_start_but_keeps_printing() {
    let mut sim = machine(vec![Fault::LoseContactOnStart {
        start: 1,
        for_seconds: 30.0,
    }]);
    assert_eq!(
        sim.start(&permit("a-1"), "toolpath"),
        StartOutcome::Indeterminate
    );
    assert_eq!(sim.observe(), Err(DriverError::Unreachable));
    sim.advance(50.0);
    assert_eq!(attempt_state(&mut sim), Some(AttemptState::Running));
    assert_eq!(sim.physical_starts(), 1);
}

#[test]
fn cancel_stops_the_attempt() {
    let mut sim = machine(vec![]);
    sim.start(&permit("a-1"), "toolpath");
    sim.advance(10.0);
    sim.cancel(&AttemptId::from("a-1")).unwrap();
    assert_eq!(attempt_state(&mut sim), Some(AttemptState::Cancelled));
}
