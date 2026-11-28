//! Interruptions: a pause the machine made needs a person (ADR 0007 of the
//! specification).

use terramold_agent::{AgentConfig, Interruption, OperatorError, Site};
use terramold_driver::Driver;
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::lifecycle::Actor;
use terramold_model::{
    AttemptId, ConditionStatus, Input, Job, JobPhase, Machine, Outcome, PauseSource, RetryPolicy,
    TaskKind, TaskPhase, digest,
};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";

struct Harness {
    site: Site<SimulatedMachine>,
    now: f64,
}

impl Harness {
    fn new(faults: Vec<Fault>) -> Self {
        let mut machine = Machine::new("printer-1");
        machine.unattended = true;
        machine.fdm_limits = Some(FdmLimits {
            max_nozzle_temperature: 260.0,
            max_bed_temperature: 100.0,
        });
        machine
            .status
            .conditions
            .set("BuildPlateClear", ConditionStatus::True);
        let sim = SimulatedMachine::new(SimConfig {
            attempt_duration: 100.0,
            faults,
        });
        let mut site = Site::new(machine, sim, AgentConfig::default());
        site.add_input("mem://part.gcode", GCODE.to_vec());
        Self { site, now: 0.0 }
    }

    fn run(&mut self, seconds: f64) {
        let mut elapsed = 0.0;
        while elapsed < seconds {
            self.site.driver_mut().advance(5.0);
            self.now += 5.0;
            elapsed += 5.0;
            self.site.reconcile(self.now);
        }
    }

    fn job(&self) -> &Job {
        self.site.job("hinge").unwrap()
    }

    fn interruption_task(&self) -> String {
        self.site
            .open_tasks()
            .find(|t| t.kind == TaskKind::ResolveInterruption)
            .expect("a ResolveInterruption task is open")
            .name
            .clone()
    }
}

fn job(retry_on: &[&str]) -> Job {
    let mut job = Job::new(
        "hinge",
        "fdm",
        Input::new(
            "toolpath",
            "mem://part.gcode",
            &digest::sha256(GCODE),
            "text/x-gcode",
        ),
    );
    job.retry_policy = RetryPolicy {
        max_attempts: 2,
        retry_on: retry_on.iter().map(|r| (*r).to_owned()).collect(),
    };
    job
}

fn runout() -> Fault {
    Fault::Interrupt {
        start: 1,
        at_fraction: 0.5,
        reason: Some("MaterialRunout".into()),
    }
}

fn interrupted(retry_on: &[&str]) -> Harness {
    let mut h = Harness::new(vec![runout()]);
    h.site.submit(job(retry_on)).unwrap();
    h.run(60.0);
    assert_eq!(h.job().status.phase, JobPhase::Paused);
    h
}

#[test]
fn a_pause_by_the_machine_records_why_and_asks_an_operator() {
    let h = interrupted(&[]);
    let pause = h.job().status.pause.clone().expect("the pause is recorded");
    assert_eq!(pause.source, PauseSource::Machine);
    assert_eq!(pause.reason, "MaterialRunout");
    assert!(pause.since > 0.0);

    let task = h.site.task(&h.interruption_task()).unwrap();
    assert_eq!(task.job.as_deref(), Some("hinge"));
    assert!(task.kind.requires_a_person());
    assert_eq!(h.site.open_tasks().count(), 1, "one task per interruption");
}

#[test]
fn only_an_operator_resumes_an_interrupted_job() {
    let mut h = interrupted(&[]);
    assert!(matches!(
        h.site.resume("hinge", Actor::Requester),
        Err(OperatorError::Interrupted)
    ));
    assert!(matches!(
        h.site.resume("hinge", Actor::Operator),
        Err(OperatorError::Interrupted)
    ));
    let task = h.interruption_task();
    assert!(matches!(
        h.site.complete_task(&task),
        Err(OperatorError::NeedsOutcome)
    ));
    assert!(matches!(
        h.site
            .resolve_interruption(&task, Interruption::Resume, Actor::Requester),
        Err(OperatorError::NotAnOperator)
    ));
    h.run(30.0);
    assert_eq!(
        h.job().status.phase,
        JobPhase::Paused,
        "Run does not resume"
    );

    h.site
        .resolve_interruption(&task, Interruption::Resume, Actor::Operator)
        .unwrap();
    let done = h.site.task(&task).unwrap();
    assert_eq!(done.phase, TaskPhase::Done);
    assert_eq!(done.outcome.as_deref(), Some("Resume"));
    h.run(5.0);
    assert_eq!(h.job().status.phase, JobPhase::Running);
    assert_eq!(h.job().status.pause, None);
    h.run(60.0);
    assert_eq!(h.job().status.phase, JobPhase::Succeeded);
}

#[test]
fn failing_an_interrupted_job_keeps_the_reason_for_the_retry_policy() {
    let mut h = interrupted(&[]);
    let task = h.interruption_task();
    h.site
        .resolve_interruption(&task, Interruption::Fail, Actor::Requester)
        .unwrap();
    assert_eq!(h.job().status.phase, JobPhase::Failed);
    let attempt = h.job().current_attempt().unwrap();
    assert_eq!(attempt.outcome, Some(Outcome::Failed));
    assert_eq!(attempt.reason.as_deref(), Some("MaterialRunout"));
    assert!(h.job().status.completion_time.is_some());

    let mut h = interrupted(&["MaterialRunout"]);
    let task = h.interruption_task();
    h.site
        .resolve_interruption(&task, Interruption::Fail, Actor::Operator)
        .unwrap();
    assert_eq!(h.job().status.phase, JobPhase::Pending);
}

#[test]
fn cancelling_an_interrupted_job_stops_the_machine() {
    let mut h = interrupted(&[]);
    let task = h.interruption_task();
    h.site
        .resolve_interruption(&task, Interruption::Cancel, Actor::Requester)
        .unwrap();
    h.run(5.0);
    assert_eq!(h.job().status.phase, JobPhase::Cancelled);
    assert_eq!(
        h.site.task(&task).unwrap().outcome.as_deref(),
        Some("Cancel")
    );
}

#[test]
fn a_machine_resumed_at_its_panel_closes_the_task() {
    let mut h = interrupted(&[]);
    let task = h.interruption_task();
    let attempt = AttemptId::from("hinge-1");
    h.site.driver_mut().resume(&attempt).unwrap();
    h.run(5.0);
    assert_eq!(h.job().status.phase, JobPhase::Running);
    assert_eq!(h.job().status.pause, None);
    assert_eq!(h.site.task(&task).unwrap().phase, TaskPhase::Cancelled);
}

#[test]
fn a_pause_without_a_reason_asks_for_attention() {
    let mut h = Harness::new(vec![Fault::Interrupt {
        start: 1,
        at_fraction: 0.2,
        reason: None,
    }]);
    h.site.submit(job(&[])).unwrap();
    h.run(40.0);
    let pause = h.job().status.pause.clone().unwrap();
    assert_eq!(pause.reason, "MachineAttention");
    assert_eq!(pause.source, PauseSource::Machine);
}

#[test]
fn a_requested_pause_is_not_an_interruption() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job(&[])).unwrap();
    h.run(20.0);
    h.site.pause("hinge", Actor::Requester).unwrap();
    h.run(5.0);
    let pause = h.job().status.pause.clone().unwrap();
    assert_eq!(pause.source, PauseSource::Requester);
    assert_eq!(pause.reason, "Requested");
    assert_eq!(h.site.open_tasks().count(), 0);

    h.site.resume("hinge", Actor::Requester).unwrap();
    h.run(5.0);
    assert_eq!(h.job().status.phase, JobPhase::Running);
    assert_eq!(h.job().status.pause, None);
}

#[test]
fn a_pause_by_an_operator_is_recorded_as_theirs() {
    let mut h = Harness::new(vec![]);
    h.site.submit(job(&[])).unwrap();
    h.run(20.0);
    h.site.pause("hinge", Actor::Operator).unwrap();
    h.run(5.0);
    assert_eq!(
        h.job().status.pause.as_ref().map(|p| p.source),
        Some(PauseSource::Operator)
    );
    assert!(h.site.pause("other", Actor::Operator).is_err());
}
