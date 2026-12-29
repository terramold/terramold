use std::collections::HashMap;

use terramold_driver::{AttemptState, Driver, StagedInput, StartOutcome};
use terramold_model::fdm::{LimitViolation, scan_gcode};
use terramold_model::lifecycle::Actor;
use terramold_model::loadout::Loadout;
use terramold_model::permit::{Blocked, StartPermit};
use terramold_model::{
    Attempt, AttemptId, ConditionStatus, Control, IllegalTransition, Integration, Job, JobPhase,
    Lease, Machine, MachinePhase, OperatorTask, Outcome, PartRemoval, Pause, PauseSource, TaskKind,
    TaskPhase, digest,
};
use thiserror::Error;

const BUILD_PLATE_CLEAR: &str = "BuildPlateClear";
const MATERIAL_LOADED: &str = "MaterialLoaded";
const OPERATOR_PRESENT: &str = "OperatorPresent";
const MACHINE_REACHABLE: &str = "MachineReachable";
/// The reason of a pause someone asked for.
const REQUESTED: &str = "Requested";
/// The reason of a pause the machine made without saying why.
const MACHINE_ATTENTION: &str = "MachineAttention";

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
    /// The Job is not executing an attempt.
    #[error("the job has no running or paused attempt")]
    NotActive,
    /// The machine or the agent paused the Job; only an operator can end
    /// the interruption, through its `ResolveInterruption` task.
    #[error("the job is interrupted and needs an operator")]
    Interrupted,
    /// The Job is not interrupted.
    #[error("the job is not interrupted")]
    NotInterrupted,
    /// Only an operator may do this.
    #[error("only an operator may do this")]
    NotAnOperator,
    /// The task must be finished with an outcome.
    #[error("the task needs an outcome")]
    NeedsOutcome,
    /// The machine refused the operation.
    #[error("the machine refused: {0}")]
    Refused(String),
}

/// How an operator ends an interruption (ADR 0007 of the specification).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interruption {
    /// Resume the attempt. Only an operator may choose it.
    Resume,
    /// Cancel the Job.
    Cancel,
    /// Fail the attempt with the interruption's reason, so the retry policy
    /// applies.
    Fail,
}

impl Interruption {
    fn outcome(self) -> &'static str {
        match self {
            Interruption::Resume => "Resume",
            Interruption::Cancel => "Cancel",
            Interruption::Fail => "Fail",
        }
    }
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
    /// A pause asked for through [`Site::pause`], until the driver reports
    /// it: the Job and who asked.
    requested_pause: Option<(String, PauseSource)>,
    /// The agent's clock at the last reconcile.
    now: f64,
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
            requested_pause: None,
            now: 0.0,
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
        self.now = now;
        self.observe(now);
        self.schedule();
        self.start_if_ready(now);
    }

    /// Records what the machine has loaded, as its driver reads it or an
    /// operator declares it. A Job that needs materials starts only when
    /// they are all loaded.
    pub fn set_loadout(&mut self, loadout: Loadout) {
        self.machine.loadout = loadout;
    }

    /// Completes an operator task and sets the conditions it satisfies.
    pub fn complete_task(&mut self, name: &str) -> Result<(), OperatorError> {
        let index = self
            .tasks
            .iter()
            .position(|t| t.name == name && t.phase.is_open())
            .ok_or(OperatorError::NoSuchTask)?;
        if self.tasks[index].kind == TaskKind::ResolveInterruption {
            return Err(OperatorError::NeedsOutcome);
        }
        self.tasks[index].phase = TaskPhase::Done;
        let task = &self.tasks[index];
        // An operator who loads a Job's materials declares the loadout.
        if task.satisfies.iter().any(|c| c == MATERIAL_LOADED) {
            let job = task.job.as_deref();
            if let Some(job) = self.jobs.iter().find(|j| Some(j.name.as_str()) == job) {
                self.machine.loadout = Loadout::declared(&job.materials);
            }
        }
        for condition in self.tasks[index].satisfies.clone() {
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

    /// Pauses a running Job at the request of `actor`. A pause someone asks
    /// for is not an interruption: the requester or an operator may resume
    /// it.
    pub fn pause(&mut self, name: &str, actor: Actor) -> Result<(), OperatorError> {
        let source = match actor {
            Actor::Requester => PauseSource::Requester,
            Actor::Operator => PauseSource::Operator,
            Actor::Agent => PauseSource::Agent,
            Actor::Driver => PauseSource::Machine,
        };
        let index = self.index_of(name)?;
        let job = &mut self.jobs[index];
        if job.status.phase != JobPhase::Running {
            return Err(OperatorError::NotActive);
        }
        let attempt = job
            .current_attempt()
            .map(|a| a.id.clone())
            .ok_or(OperatorError::NotActive)?;
        self.driver
            .pause(&attempt)
            .map_err(|e| OperatorError::Refused(e.to_string()))?;
        self.jobs[index].control = Control::Pause;
        self.requested_pause = Some((name.to_owned(), source));
        Ok(())
    }

    /// Resumes a Job that was paused on request. An interrupted Job can only
    /// be resumed through [`Site::resolve_interruption`].
    pub fn resume(&mut self, name: &str, actor: Actor) -> Result<(), OperatorError> {
        let index = self.index_of(name)?;
        let job = &self.jobs[index];
        if job.status.phase != JobPhase::Paused {
            return Err(OperatorError::NotActive);
        }
        if job
            .status
            .pause
            .as_ref()
            .is_none_or(|p| p.source.is_interruption())
        {
            return Err(OperatorError::Interrupted);
        }
        if !matches!(actor, Actor::Requester | Actor::Operator) {
            return Err(OperatorError::NotAnOperator);
        }
        let attempt = job
            .current_attempt()
            .map(|a| a.id.clone())
            .ok_or(OperatorError::NotActive)?;
        self.driver
            .resume(&attempt)
            .map_err(|e| OperatorError::Refused(e.to_string()))?;
        self.jobs[index].control = Control::Run;
        Ok(())
    }

    /// Ends an interruption through its `ResolveInterruption` task. Only an
    /// operator may resume; cancelling or failing moves the machine toward
    /// a safer state, so a requester may choose them too.
    pub fn resolve_interruption(
        &mut self,
        task: &str,
        choice: Interruption,
        actor: Actor,
    ) -> Result<(), OperatorError> {
        let task_index = self
            .tasks
            .iter()
            .position(|t| {
                t.name == task && t.phase.is_open() && t.kind == TaskKind::ResolveInterruption
            })
            .ok_or(OperatorError::NoSuchTask)?;
        if actor == Actor::Driver || (choice == Interruption::Resume && actor != Actor::Operator) {
            return Err(OperatorError::NotAnOperator);
        }
        let job_name = self.tasks[task_index]
            .job
            .clone()
            .ok_or(OperatorError::NoSuchJob)?;
        let index = self.index_of(&job_name)?;
        let job = &self.jobs[index];
        let Some(pause) = job
            .status
            .pause
            .clone()
            .filter(|p| job.status.phase == JobPhase::Paused && p.source.is_interruption())
        else {
            return Err(OperatorError::NotInterrupted);
        };
        let attempt = job
            .current_attempt()
            .map(|a| a.id.clone())
            .ok_or(OperatorError::NotActive)?;

        match choice {
            Interruption::Resume => {
                self.driver
                    .resume(&attempt)
                    .map_err(|e| OperatorError::Refused(e.to_string()))?;
            }
            Interruption::Cancel => self.cancel(&job_name, actor)?,
            Interruption::Fail => {
                self.driver
                    .cancel(&attempt)
                    .map_err(|e| OperatorError::Refused(e.to_string()))?;
                let now = self.now;
                let job = &mut self.jobs[index];
                let retry = job.may_retry(&pause.reason);
                if let Some(attempt) = job.current_attempt_mut() {
                    attempt.outcome = Some(Outcome::Failed);
                    attempt.completion_time = Some(now);
                    attempt.reason = Some(pause.reason.clone());
                }
                let next = if retry {
                    (JobPhase::Pending, Actor::Agent)
                } else {
                    (JobPhase::Failed, Actor::Operator)
                };
                job.transition(next.0, next.1)?;
                job.status.pause = None;
                if job.status.phase.is_terminal() {
                    job.status.completion_time = Some(now);
                }
                self.end_job(index, Some(()));
            }
        }
        let task = &mut self.tasks[task_index];
        task.phase = TaskPhase::Done;
        task.outcome = Some(choice.outcome().to_owned());
        Ok(())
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
            AttemptState::Running => {
                leave_for(job, JobPhase::Running);
                self.clear_pause(index);
            }
            AttemptState::Paused => {
                if job.status.phase != JobPhase::Paused {
                    leave_for(job, JobPhase::Running);
                    let _ = job.transition(JobPhase::Paused, Actor::Driver);
                }
                if job.status.pause.is_none() {
                    let requested = self
                        .requested_pause
                        .take()
                        .filter(|(name, _)| *name == job.name);
                    let pause = match requested {
                        Some((_, source)) => Pause {
                            source,
                            reason: REQUESTED.into(),
                            message: None,
                            since: now,
                        },
                        None => Pause {
                            source: PauseSource::Machine,
                            reason: reported
                                .pause_reason
                                .unwrap_or_else(|| MACHINE_ATTENTION.into()),
                            message: None,
                            since: now,
                        },
                    };
                    let interruption = pause.source.is_interruption();
                    job.status.pause = Some(pause);
                    if interruption {
                        let name = job.name.clone();
                        self.open_interruption_task(&name);
                    }
                }
            }
            AttemptState::Succeeded => self.finish(index, now, Outcome::Succeeded, None),
            AttemptState::Cancelled => self.finish(index, now, Outcome::Cancelled, None),
            AttemptState::Failed { reason } => {
                self.finish(index, now, Outcome::Failed, Some(reason))
            }
        }
    }

    /// Forgets the pause of a Job that runs or ended, and closes an
    /// interruption task nobody answered: the machine resumed or stopped
    /// without it, for example from its panel.
    fn clear_pause(&mut self, index: usize) {
        let job = &mut self.jobs[index];
        if job.status.pause.take().is_none() {
            return;
        }
        if job.control == Control::Pause {
            job.control = Control::Run;
        }
        let name = job.name.clone();
        for task in self.tasks.iter_mut().filter(|t| {
            t.kind == TaskKind::ResolveInterruption
                && t.phase.is_open()
                && t.job.as_deref() == Some(name.as_str())
        }) {
            task.phase = TaskPhase::Cancelled;
        }
    }

    fn open_interruption_task(&mut self, job: &str) {
        let exists = self
            .open_tasks()
            .any(|t| t.kind == TaskKind::ResolveInterruption && t.job.as_deref() == Some(job));
        if exists {
            return;
        }
        self.task_counter += 1;
        self.tasks.push(OperatorTask {
            name: format!("{}-task-{}", self.machine.name, self.task_counter),
            kind: TaskKind::ResolveInterruption,
            machine: self.machine.name.clone(),
            job: Some(job.to_owned()),
            satisfies: Vec::new(),
            phase: TaskPhase::Open,
            outcome: None,
        });
    }

    /// Records how the current attempt of a Job ended, as the driver reported.
    fn finish(&mut self, index: usize, now: f64, outcome: Outcome, reason: Option<String>) {
        self.clear_pause(index);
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
        if !job.materials.is_empty() {
            let loaded = if self.machine.loadout.satisfies(&job.materials) {
                ConditionStatus::True
            } else {
                ConditionStatus::False
            };
            self.machine.status.conditions.set(MATERIAL_LOADED, loaded);
            required.push(MATERIAL_LOADED);
        }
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
            outcome: None,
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
