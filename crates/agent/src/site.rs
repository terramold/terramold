use std::collections::HashMap;

use terramold_driver::{AttemptState, Driver, StagedInput, StartOutcome};
use terramold_model::fdm::{LimitViolation, scan_gcode};
use terramold_model::lifecycle::Actor;
use terramold_model::permit::{Blocked, StartPermit};
use terramold_model::{
    Attempt, AttemptId, ConditionStatus, Control, IllegalTransition, Integration, Job, JobPhase,
    Lease, Machine, MachinePhase, OperatorTask, Outcome, PartRemoval, TaskKind, TaskPhase, digest,
};
use thiserror::Error;

const BUILD_PLATE_CLEAR: &str = "BuildPlateClear";
const OPERATOR_PRESENT: &str = "OperatorPresent";
const MACHINE_REACHABLE: &str = "MachineReachable";

/// Settings of the agent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentConfig {
    /// Seconds to wait for a start to be confirmed before the Job becomes
    /// `Unknown`.
    pub start_timeout: f64,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            start_timeout: 30.0,
        }
    }
}

/// Why a Job was not accepted.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum SubmitError {
    /// Another Job has the same name.
    #[error("a job with this name already exists")]
    DuplicateName,
    /// The input is not available to the agent.
    #[error("the input cannot be found")]
    InputNotFound,
    /// The input does not match its digest.
    #[error("the input does not match its digest")]
    DigestMismatch,
    /// The machine does not declare the limits needed to check the input.
    #[error("the machine declares no safety limits for this process")]
    MissingLimits,
    /// The input would exceed the machine's safety limits.
    #[error("the input exceeds the machine's safety limits: {0:?}")]
    LimitExceeded(Vec<LimitViolation>),
}

/// An operator action that could not be applied.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OperatorError {
    /// No Job has this name.
    #[error("no such job")]
    NoSuchJob,
    /// No open task has this name.
    #[error("no such open task")]
    NoSuchTask,
    /// The Job is not in the phase the action needs.
    #[error(transparent)]
    Illegal(#[from] IllegalTransition),
}

/// How an operator resolves a Job whose outcome is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The attempt never had a physical effect, so a new attempt is safe.
    NoPhysicalEffect,
    /// The attempt completed.
    Succeeded,
    /// The attempt failed.
    Failed,
    /// Abandon the Job.
    Cancelled,
}

/// One machine, its driver, and the Jobs and operator tasks that use it.
#[derive(Debug)]
pub struct Site<D> {
    machine: Machine,
    driver: D,
    config: AgentConfig,
    holder: String,
    jobs: Vec<Job>,
    tasks: Vec<OperatorTask>,
    inputs: HashMap<String, Vec<u8>>,
    starting_since: Option<f64>,
    task_counter: u64,
}

impl<D: Driver> Site<D> {
    /// Creates a site for one machine.
    pub fn new(machine: Machine, driver: D, config: AgentConfig) -> Self {
        let holder = format!("agent/{}", machine.name);
        Self {
            machine,
            driver,
            config,
            holder,
            jobs: Vec::new(),
            tasks: Vec::new(),
            inputs: HashMap::new(),
            starting_since: None,
            task_counter: 0,
        }
    }

    /// Makes an input available under its URI.
    pub fn add_input(&mut self, uri: &str, bytes: Vec<u8>) {
        self.inputs.insert(uri.to_owned(), bytes);
    }

    /// The machine and its observed state.
    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// The driver.
    pub fn driver(&self) -> &D {
        &self.driver
    }

    /// The driver, mutably.
    pub fn driver_mut(&mut self) -> &mut D {
        &mut self.driver
    }

    /// A Job by name.
    pub fn job(&self, name: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.name == name)
    }

    /// Every Job, in submission order.
    pub fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter()
    }

    /// An operator task by name, in any phase.
    pub fn task(&self, name: &str) -> Option<&OperatorTask> {
        self.tasks.iter().find(|t| t.name == name)
    }

    /// Operator tasks that still need someone.
    pub fn open_tasks(&self) -> impl Iterator<Item = &OperatorTask> {
        self.tasks.iter().filter(|t| t.phase.is_open())
    }

    /// Accepts a Job after checking its input and the safety limits.
    pub fn submit(&mut self, job: Job) -> Result<(), SubmitError> {
        if self.job(&job.name).is_some() {
            return Err(SubmitError::DuplicateName);
        }
        let bytes = self
            .inputs
            .get(&job.input.uri)
            .ok_or(SubmitError::InputNotFound)?;
        if !digest::matches(bytes, &job.input.digest) {
            return Err(SubmitError::DigestMismatch);
        }
        if job.process == "fdm" && job.input.media_type == "text/x-gcode" {
            let limits = self.machine.fdm_limits.ok_or(SubmitError::MissingLimits)?;
            let peaks = scan_gcode(&String::from_utf8_lossy(bytes));
            limits.check(&peaks).map_err(SubmitError::LimitExceeded)?;
        }
        self.jobs.push(job);
        Ok(())
    }

    /// Observes the machine and moves every Job forward. `now` is the
    /// agent's clock in seconds.
    pub fn reconcile(&mut self, now: f64) {
        self.observe(now);
        self.schedule();
        self.start_if_ready(now);
    }

    /// Completes an operator task and sets the conditions it satisfies.
    pub fn complete_task(&mut self, name: &str) -> Result<(), OperatorError> {
        let task = self
            .tasks
            .iter_mut()
            .find(|t| t.name == name && t.phase.is_open())
            .ok_or(OperatorError::NoSuchTask)?;
        task.phase = TaskPhase::Done;
        for condition in task.satisfies.clone() {
            self.machine
                .status
                .conditions
                .set(&condition, ConditionStatus::True);
        }
        Ok(())
    }

    /// Cancels a Job. A Job whose outcome is unknown can only be cancelled by
    /// an operator.
    pub fn cancel(&mut self, name: &str, actor: Actor) -> Result<(), OperatorError> {
        let index = self.index_of(name)?;
        let job = &mut self.jobs[index];
        match job.status.phase {
            JobPhase::Running | JobPhase::Paused => {
                job.control = Control::Cancel;
                let attempt = job.current_attempt().map(|a| a.id.clone());
                if let Some(attempt) = attempt {
                    // A failure here is retried on the next reconcile.
                    let _ = self.driver.cancel(&attempt);
                }
                Ok(())
            }
            JobPhase::Unknown if actor != Actor::Operator => Err(IllegalTransition {
                from: JobPhase::Unknown,
                to: JobPhase::Cancelled,
                actor,
            }
            .into()),
            _ => {
                job.transition(JobPhase::Cancelled, actor)?;
                self.end_job(index, None);
                Ok(())
            }
        }
    }

    /// Resolves a Job in `Unknown` after an operator checked the machine.
    pub fn resolve_unknown(
        &mut self,
        name: &str,
        resolution: Resolution,
    ) -> Result<(), OperatorError> {
        let index = self.index_of(name)?;
        let (to, outcome, reason) = match resolution {
            Resolution::NoPhysicalEffect => {
                (JobPhase::Pending, Outcome::Failed, "NoPhysicalEffect")
            }
            Resolution::Succeeded => (JobPhase::Succeeded, Outcome::Succeeded, "OperatorConfirmed"),
            Resolution::Failed => (JobPhase::Failed, Outcome::Failed, "OperatorConfirmed"),
            Resolution::Cancelled => (JobPhase::Cancelled, Outcome::Cancelled, "OperatorAbort"),
        };
        let job = &mut self.jobs[index];
        if job.status.phase != JobPhase::Unknown {
            return Err(IllegalTransition {
                from: job.status.phase,
                to,
                actor: Actor::Operator,
            }
            .into());
        }
        job.transition(to, Actor::Operator)?;
        if let Some(attempt) = job.current_attempt_mut() {
            attempt.outcome = Some(outcome);
            attempt.reason = Some(reason.to_owned());
        }
        let physical = resolution != Resolution::NoPhysicalEffect;
        self.end_job(index, physical.then_some(()));
        Ok(())
    }

    fn index_of(&self, name: &str) -> Result<usize, OperatorError> {
        self.jobs
            .iter()
            .position(|j| j.name == name)
            .ok_or(OperatorError::NoSuchJob)
    }

    fn active_index(&self) -> Option<usize> {
        self.jobs.iter().position(|j| j.status.phase.is_active())
    }

    fn observe(&mut self, now: f64) {
        let conditions = &mut self.machine.status.conditions;
        let observation = match self.driver.observe() {
            Ok(observation) => {
                conditions.set(MACHINE_REACHABLE, ConditionStatus::True);
                observation
            }
            Err(_) => {
                conditions.set(MACHINE_REACHABLE, ConditionStatus::False);
                self.machine.status.phase = MachinePhase::Offline;
                if let Some(index) = self.active_index() {
                    let job = &mut self.jobs[index];
                    if job.status.phase != JobPhase::Unknown {
                        let lost = job.transition(JobPhase::Unknown, Actor::Agent);
                        debug_assert!(lost.is_ok(), "{lost:?}");
                        if let Some(attempt) = job.current_attempt_mut() {
                            attempt
                                .reason
                                .get_or_insert_with(|| "ConnectionLost".into());
                        }
                    }
                }
                return;
            }
        };
        self.machine.status.phase = observation.phase;

        let Some(index) = self.active_index() else {
            return;
        };
        let job = &mut self.jobs[index];
        let current = job.current_attempt().map(|a| a.id.clone());
        let reported = observation
            .attempt
            .filter(|a| Some(&a.id) == current.as_ref());
        let Some(reported) = reported else {
            let timed_out = self
                .starting_since
                .is_some_and(|t| now - t > self.config.start_timeout);
            if job.status.phase == JobPhase::Starting && timed_out {
                let _ = job.transition(JobPhase::Unknown, Actor::Agent);
                if let Some(attempt) = job.current_attempt_mut() {
                    attempt.reason = Some("StartUnconfirmed".into());
                }
            } else if matches!(job.status.phase, JobPhase::Running | JobPhase::Paused) {
                let _ = job.transition(JobPhase::Unknown, Actor::Agent);
            }
            return;
        };

        job.status.progress = Some(reported.progress);
        match reported.state {
            AttemptState::Running => leave_for(job, JobPhase::Running),
            AttemptState::Paused => {
                leave_for(job, JobPhase::Running);
                let _ = job.transition(JobPhase::Paused, Actor::Driver);
            }
            AttemptState::Succeeded => self.finish(index, now, Outcome::Succeeded, None),
            AttemptState::Cancelled => self.finish(index, now, Outcome::Cancelled, None),
            AttemptState::Failed { reason } => {
                self.finish(index, now, Outcome::Failed, Some(reason))
            }
        }
    }

    /// Records how the current attempt of a Job ended, as the driver reported.
    fn finish(&mut self, index: usize, now: f64, outcome: Outcome, reason: Option<String>) {
        let job = &mut self.jobs[index];
        // The machine reported the attempt, so the Job leaves Starting or
        // Unknown through Running before it ends.
        leave_for(job, JobPhase::Running);
        if let Some(attempt) = job.current_attempt_mut() {
            attempt.outcome = Some(outcome);
            attempt.completion_time = Some(now);
            attempt.reason = reason.clone();
        }
        let next = match (outcome, reason) {
            (Outcome::Succeeded, _) => (JobPhase::Succeeded, Actor::Driver),
            (Outcome::Cancelled, _) => (JobPhase::Cancelled, Actor::Driver),
            (Outcome::Failed, Some(reason)) if job.may_retry(&reason) => {
                (JobPhase::Pending, Actor::Agent)
            }
            (Outcome::Failed, _) => (JobPhase::Failed, Actor::Driver),
        };
        let moved = job.transition(next.0, next.1);
        debug_assert!(moved.is_ok(), "{moved:?}");
        if job.status.phase.is_terminal() {
            job.status.completion_time = Some(now);
        }
        self.end_job(index, Some(()));
    }

    /// Releases the lease after an attempt or a cancellation. When the
    /// attempt touched the machine, the plate must be cleared again.
    fn end_job(&mut self, index: usize, physical_effect: Option<()>) {
        let name = self.jobs[index].name.clone();
        if self
            .machine
            .status
            .lease
            .as_ref()
            .is_some_and(|l| l.job == name)
        {
            self.machine.status.lease = None;
        }
        self.starting_since = None;
        if physical_effect.is_some() {
            self.machine
                .status
                .conditions
                .set(OPERATOR_PRESENT, ConditionStatus::Unknown);
            if self.machine.part_removal == PartRemoval::Operator {
                self.machine
                    .status
                    .conditions
                    .set(BUILD_PLATE_CLEAR, ConditionStatus::False);
                self.ensure_task(BUILD_PLATE_CLEAR, &name);
            }
        }
    }

    fn schedule(&mut self) {
        let ready = self.machine.status.lease.is_none()
            && self.machine.status.phase == MachinePhase::Idle
            && self.machine.integration == Integration::Controlled
            && self.active_index().is_none();
        if !ready {
            return;
        }
        let Some(job) = self
            .jobs
            .iter_mut()
            .find(|j| j.status.phase == JobPhase::Pending && j.control == Control::Run)
        else {
            return;
        };
        if job.transition(JobPhase::Scheduled, Actor::Agent).is_ok() {
            self.machine.status.lease = Some(Lease {
                holder: self.holder.clone(),
                job: job.name.clone(),
            });
        }
    }

    fn start_if_ready(&mut self, now: f64) {
        let Some(lease) = self.machine.status.lease.clone() else {
            return;
        };
        let Ok(index) = self.index_of(&lease.job) else {
            return;
        };
        if self.jobs[index].status.phase != JobPhase::Scheduled {
            return;
        }

        let job = &self.jobs[index];
        let mut required = self.machine.default_preconditions();
        required.extend(job.preconditions.iter().map(String::as_str));
        let attempt_id = AttemptId::from(format!("{}-{}", job.name, job.status.attempts.len() + 1));
        let permit = match StartPermit::authorize(
            Some(&lease),
            &job.name,
            &self.machine.name,
            &required,
            &self.machine.status.conditions,
            attempt_id.clone(),
        ) {
            Ok(permit) => permit,
            Err(Blocked::Unmet(unmet)) => {
                let name = job.name.clone();
                for condition in unmet {
                    self.ensure_task(&condition, &name);
                }
                return;
            }
            Err(_) => return,
        };

        let Some(bytes) = self.inputs.get(&job.input.uri) else {
            return;
        };
        let staged = StagedInput {
            name: job.input.name.clone(),
            digest: job.input.digest.clone(),
            bytes: bytes.clone(),
        };
        // Staging has no physical effect, so a failure is retried on the next
        // reconcile.
        if self.driver.stage(&staged).is_err() {
            return;
        }

        let job = &mut self.jobs[index];
        if job.transition(JobPhase::Starting, Actor::Agent).is_err() {
            return;
        }
        let mut attempt = Attempt::new(attempt_id, &self.machine.name);
        attempt.start_time = Some(now);
        job.status.attempts.push(attempt);
        self.starting_since = Some(now);

        // The only place where work starts. It runs once per attempt.
        match self.driver.start(&permit, &staged.name) {
            StartOutcome::Accepted => {
                let _ = self.jobs[index].transition(JobPhase::Running, Actor::Driver);
            }
            StartOutcome::Indeterminate => {
                let job = &mut self.jobs[index];
                let _ = job.transition(JobPhase::Unknown, Actor::Agent);
                if let Some(attempt) = job.current_attempt_mut() {
                    attempt.reason = Some("StartUnconfirmed".into());
                }
            }
            StartOutcome::Rejected { reason } => {
                let job = &mut self.jobs[index];
                let retry = job.may_retry(&reason);
                if let Some(attempt) = job.current_attempt_mut() {
                    attempt.outcome = Some(Outcome::Failed);
                    attempt.completion_time = Some(now);
                    attempt.reason = Some(reason);
                }
                let next = if retry {
                    JobPhase::Pending
                } else {
                    JobPhase::Failed
                };
                let _ = job.transition(next, Actor::Agent);
                if job.status.phase.is_terminal() {
                    job.status.completion_time = Some(now);
                }
                // A rejected start had no physical effect.
                self.end_job(index, None);
            }
        }
    }

    fn ensure_task(&mut self, condition: &str, job: &str) {
        let exists = self
            .open_tasks()
            .any(|t| t.satisfies.iter().any(|c| c == condition));
        if exists {
            return;
        }
        self.task_counter += 1;
        self.tasks.push(OperatorTask {
            name: format!("{}-task-{}", self.machine.name, self.task_counter),
            kind: TaskKind::for_precondition(condition),
            machine: self.machine.name.clone(),
            job: Some(job.to_owned()),
            satisfies: vec![condition.to_owned()],
            phase: TaskPhase::Open,
        });
    }
}

/// Moves a Job that the driver reports as executing out of `Starting` or
/// `Unknown` and into `Running`.
fn leave_for(job: &mut Job, target: JobPhase) {
    if matches!(
        job.status.phase,
        JobPhase::Starting | JobPhase::Unknown | JobPhase::Paused
    ) {
        let _ = job.transition(target, Actor::Driver);
    }
}
