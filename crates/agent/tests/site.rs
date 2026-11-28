//! End-to-end behaviour of an agent driving one simulated printer.

use terramold_agent::{AgentConfig, Resolution, Site, SubmitError};
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::lifecycle::Actor;
use terramold_model::{
    ConditionStatus, Input, Job, JobPhase, Machine, Outcome, RetryPolicy, TaskKind, digest,
};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";
const HOT_GCODE: &[u8] = b"M109 S320\nG28\n";
const DURATION: f64 = 100.0;

struct Harness {
    site: Site<SimulatedMachine>,
    now: f64,
}

impl Harness {
    fn new(faults: Vec<Fault>) -> Self {
        Self::with_machine(printer(), faults)
    }

    fn with_machine(machine: Machine, faults: Vec<Fault>) -> Self {
        let sim = SimulatedMachine::new(SimConfig {
            attempt_duration: DURATION,
            faults,
        });
        let mut site = Site::new(
            machine,
            sim,
            AgentConfig {
                start_timeout: 30.0,
            },
        );
        site.add_input("mem://part.gcode", GCODE.to_vec());
        site.add_input("mem://hot.gcode", HOT_GCODE.to_vec());
        Self { site, now: 0.0 }
    }

    /// Advances the simulated machine and the agent clock together.
    fn run(&mut self, seconds: f64) {
        let step = 5.0;
        let mut elapsed = 0.0;
        while elapsed < seconds {
            self.site.driver_mut().advance(step);
            self.now += step;
            elapsed += step;
            self.site.reconcile(self.now);
        }
    }

    fn phase(&self, job: &str) -> JobPhase {
        self.site.job(job).unwrap().status.phase
    }

    fn clear_plate(&mut self) {
        let task = self
            .site
            .open_tasks()
            .find(|t| t.kind == TaskKind::RemovePart)
            .expect("a RemovePart task is open")
            .name
            .clone();
        self.site.complete_task(&task).unwrap();
    }
}

fn printer() -> Machine {
    let mut m = Machine::new("printer-1");
    m.unattended = true;
    m.fdm_limits = Some(FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    });
    m.status
        .conditions
        .set("BuildPlateClear", ConditionStatus::True);
    m
}

fn job(name: &str) -> Job {
    Job::new(
        name,
        "fdm",
        Input::new(
            "toolpath",
            "mem://part.gcode",
            &digest::sha256(GCODE),
            "text/x-gcode",
        ),
    )
}

#[test]
fn runs_a_job_to_success_and_asks_for_the_plate_to_be_cleared() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("bracket")).unwrap();
    h.run(5.0);
    assert_eq!(h.phase("bracket"), JobPhase::Running);
    h.run(DURATION + 10.0);

    let job = h.site.job("bracket").unwrap();
    assert_eq!(job.status.phase, JobPhase::Succeeded);
    assert_eq!(job.status.attempts.len(), 1);
    assert_eq!(job.status.attempts[0].outcome, Some(Outcome::Succeeded));
    assert!(h.site.machine().status.lease.is_none());
    assert_eq!(
        h.site.machine().status.conditions.get("BuildPlateClear"),
        ConditionStatus::False
    );
    assert!(h.site.open_tasks().any(|t| t.kind == TaskKind::RemovePart));
    assert_eq!(h.site.driver().physical_starts(), 1);
}

#[test]
fn waits_for_a_clear_plate_before_starting_the_next_job() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("first")).unwrap();
    h.site.submit(job("second")).unwrap();
    h.run(DURATION + 20.0);
    assert_eq!(h.phase("first"), JobPhase::Succeeded);
    assert_eq!(h.phase("second"), JobPhase::Scheduled);
    h.run(50.0);
    assert_eq!(
        h.phase("second"),
        JobPhase::Scheduled,
        "must not start on a dirty plate"
    );
    assert_eq!(h.site.driver().physical_starts(), 1);

    h.clear_plate();
    h.run(10.0);
    assert_eq!(h.phase("second"), JobPhase::Running);
}

#[test]
fn an_unconfirmed_start_becomes_unknown_and_is_never_resent() {
    let mut h = Harness::new(vec![Fault::LoseContactOnStart {
        start: 1,
        for_seconds: 60.0,
    }]);
    h.site.submit(job("bracket")).unwrap();
    h.run(5.0);
    assert_eq!(h.phase("bracket"), JobPhase::Unknown);
    h.run(40.0);
    assert_eq!(h.phase("bracket"), JobPhase::Unknown);
    assert_eq!(h.site.driver().physical_starts(), 1);

    // Contact comes back while the machine is still printing the attempt.
    h.run(30.0);
    assert_eq!(h.phase("bracket"), JobPhase::Running);
    h.run(DURATION);
    assert_eq!(h.phase("bracket"), JobPhase::Succeeded);
    assert_eq!(h.site.driver().physical_starts(), 1);
}

#[test]
fn losing_contact_during_a_run_makes_the_job_unknown() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("bracket")).unwrap();
    h.run(20.0);
    h.site.driver_mut().set_reachable(false);
    h.run(10.0);
    assert_eq!(h.phase("bracket"), JobPhase::Unknown);
    assert_eq!(
        h.site.machine().status.conditions.get("MachineReachable"),
        ConditionStatus::False
    );
}

#[test]
fn only_an_operator_can_release_an_unknown_job_for_a_new_attempt() {
    let mut h = Harness::new(vec![Fault::LoseContactOnStart {
        start: 1,
        for_seconds: 1000.0,
    }]);
    let mut j = job("bracket");
    j.retry_policy = RetryPolicy {
        max_attempts: 2,
        retry_on: vec!["StartUnconfirmed".into()],
    };
    h.site.submit(j).unwrap();
    h.run(100.0);
    assert_eq!(
        h.phase("bracket"),
        JobPhase::Unknown,
        "the agent never retries on its own"
    );

    h.site
        .resolve_unknown("bracket", Resolution::NoPhysicalEffect)
        .unwrap();
    assert_eq!(h.phase("bracket"), JobPhase::Pending);
    let attempt = &h.site.job("bracket").unwrap().status.attempts[0];
    assert_eq!(attempt.outcome, Some(Outcome::Failed));
}

#[test]
fn retries_a_listed_failure_with_a_new_attempt() {
    let mut h = Harness::new(vec![Fault::FailAttempt {
        start: 1,
        at_fraction: 0.2,
        reason: "AdhesionFailure".into(),
    }]);
    let mut j = job("bracket");
    j.retry_policy = RetryPolicy {
        max_attempts: 2,
        retry_on: vec!["AdhesionFailure".into()],
    };
    h.site.submit(j).unwrap();
    h.run(30.0);
    // The Job is back in the queue and holds the lease for its next attempt.
    assert_eq!(h.phase("bracket"), JobPhase::Scheduled);
    assert_eq!(h.site.job("bracket").unwrap().status.attempts.len(), 1);

    // The failed print is still on the plate: no new attempt until it is cleared.
    h.run(20.0);
    assert_eq!(h.site.driver().physical_starts(), 1);
    h.clear_plate();
    h.run(DURATION + 20.0);

    let job = h.site.job("bracket").unwrap();
    assert_eq!(job.status.phase, JobPhase::Succeeded);
    assert_eq!(job.status.attempts.len(), 2);
    assert_ne!(job.status.attempts[0].id, job.status.attempts[1].id);
    assert_eq!(
        job.status.attempts[0].reason.as_deref(),
        Some("AdhesionFailure")
    );
}

#[test]
fn does_not_retry_a_failure_outside_the_policy() {
    let mut h = Harness::new(vec![Fault::FailAttempt {
        start: 1,
        at_fraction: 0.2,
        reason: "NozzleClog".into(),
    }]);
    let mut j = job("bracket");
    j.retry_policy = RetryPolicy {
        max_attempts: 3,
        retry_on: vec!["AdhesionFailure".into()],
    };
    h.site.submit(j).unwrap();
    h.run(40.0);
    assert_eq!(h.phase("bracket"), JobPhase::Failed);
    assert_eq!(h.site.driver().physical_starts(), 1);
}

#[test]
fn rejects_an_input_that_exceeds_the_safety_limits() {
    let mut h = Harness::new(vec![]);
    let j = Job::new(
        "hot",
        "fdm",
        Input::new(
            "toolpath",
            "mem://hot.gcode",
            &digest::sha256(HOT_GCODE),
            "text/x-gcode",
        ),
    );
    let err = h.site.submit(j).unwrap_err();
    assert!(matches!(err, SubmitError::LimitExceeded(_)), "{err:?}");
    assert!(h.site.job("hot").is_none());
}

#[test]
fn rejects_an_input_whose_digest_does_not_match() {
    let mut h = Harness::new(vec![]);
    let j = Job::new(
        "tampered",
        "fdm",
        Input::new(
            "toolpath",
            "mem://part.gcode",
            &digest::sha256(b"other"),
            "text/x-gcode",
        ),
    );
    assert_eq!(h.site.submit(j).unwrap_err(), SubmitError::DigestMismatch);
}

#[test]
fn rejects_an_input_it_cannot_find() {
    let mut h = Harness::new(vec![]);
    let j = Job::new(
        "missing",
        "fdm",
        Input::new(
            "toolpath",
            "mem://missing.gcode",
            &digest::sha256(GCODE),
            "text/x-gcode",
        ),
    );
    assert_eq!(h.site.submit(j).unwrap_err(), SubmitError::InputNotFound);
}

#[test]
fn a_supervised_machine_waits_for_an_operator_to_be_present() {
    let mut machine = printer();
    machine.unattended = false;
    let mut h = Harness::with_machine(machine, vec![]);
    h.site.submit(job("bracket")).unwrap();
    h.run(20.0);
    assert_eq!(h.phase("bracket"), JobPhase::Scheduled);
    let task = h
        .site
        .open_tasks()
        .find(|t| t.kind == TaskKind::ConfirmPresence)
        .expect("presence is requested")
        .name
        .clone();
    assert_eq!(
        h.site
            .open_tasks()
            .filter(|t| t.kind == TaskKind::ConfirmPresence)
            .count(),
        1
    );
    h.site.complete_task(&task).unwrap();
    h.run(10.0);
    assert_eq!(h.phase("bracket"), JobPhase::Running);
}

#[test]
fn a_requester_can_cancel_a_running_job() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("bracket")).unwrap();
    h.run(20.0);
    h.site.cancel("bracket", Actor::Requester).unwrap();
    h.run(5.0);
    assert_eq!(h.phase("bracket"), JobPhase::Cancelled);
    assert!(h.site.machine().status.lease.is_none());
}

#[test]
fn duplicate_job_names_are_rejected() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("bracket")).unwrap();
    assert_eq!(
        h.site.submit(job("bracket")).unwrap_err(),
        SubmitError::DuplicateName
    );
}

#[test]
fn lists_every_job_in_submission_order() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("first")).unwrap();
    h.site.submit(job("second")).unwrap();
    let names: Vec<_> = h.site.jobs().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["first", "second"]);
}

#[test]
fn finds_a_task_by_name_whatever_its_phase() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job("bracket")).unwrap();
    h.run(DURATION + 10.0);
    let name = h.site.open_tasks().next().unwrap().name.clone();
    h.site.complete_task(&name).unwrap();
    let task = h.site.task(&name).expect("completed tasks stay visible");
    assert_eq!(task.phase, terramold_model::TaskPhase::Done);
    assert!(h.site.task("no-such-task").is_none());
}
