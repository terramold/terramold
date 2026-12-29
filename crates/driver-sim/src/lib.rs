//! A simulated machine for tests and scheduling experiments.
//!
//! The simulator runs on a virtual clock that tests advance explicitly, and
//! reproduces scripted faults deterministically.

pub mod farm;

use std::collections::{HashMap, HashSet};

use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

/// A scripted fault. `start` counts physical starts from 1.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// The attempt of the given start fails once it reaches a fraction.
    FailAttempt {
        /// Which physical start.
        start: u32,
        /// Progress at which it fails.
        at_fraction: f64,
        /// The failure reason.
        reason: String,
    },
    /// The machine begins the attempt but contact is lost right after the
    /// command, for some time.
    LoseContactOnStart {
        /// Which physical start.
        start: u32,
        /// How long contact stays lost.
        for_seconds: f64,
    },
    /// The machine pauses the attempt of the given start on its own once it
    /// reaches a fraction, as after a filament runout.
    Interrupt {
        /// Which physical start.
        start: u32,
        /// Progress at which it pauses.
        at_fraction: f64,
        /// The reason the machine gives, if any.
        reason: Option<String>,
    },
}

/// Settings of a simulated machine.
#[derive(Debug, Clone, PartialEq)]
pub struct SimConfig {
    /// How long every attempt takes, in seconds.
    pub attempt_duration: f64,
    /// Scripted faults.
    pub faults: Vec<Fault>,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            attempt_duration: 60.0,
            faults: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct Run {
    id: AttemptId,
    start: u32,
    elapsed: f64,
    state: AttemptState,
    pause_reason: Option<String>,
    interrupted: bool,
}

/// A simulated controlled machine with onboard execution.
#[derive(Debug, Clone)]
pub struct SimulatedMachine {
    config: SimConfig,
    clock: f64,
    staged: HashMap<String, String>,
    seen: HashSet<AttemptId>,
    physical_starts: u32,
    run: Option<Run>,
    unreachable_until: Option<f64>,
    forced_unreachable: bool,
}

impl SimulatedMachine {
    /// Creates an idle machine.
    pub fn new(config: SimConfig) -> Self {
        Self {
            config,
            clock: 0.0,
            staged: HashMap::new(),
            seen: HashSet::new(),
            physical_starts: 0,
            run: None,
            unreachable_until: None,
            forced_unreachable: false,
        }
    }

    /// How many times the machine actually began work.
    pub fn physical_starts(&self) -> u32 {
        self.physical_starts
    }

    /// Makes the machine reachable or unreachable until told otherwise.
    pub fn set_reachable(&mut self, reachable: bool) {
        self.forced_unreachable = !reachable;
    }

    /// Advances the virtual clock.
    pub fn advance(&mut self, seconds: f64) {
        self.clock += seconds;
        let duration = self.config.attempt_duration;
        let Some(run) = self.run.as_mut() else { return };
        if !matches!(run.state, AttemptState::Running) {
            return;
        }
        run.elapsed = (run.elapsed + seconds).min(duration);
        let fraction = run.elapsed / duration;
        let failure = self.config.faults.iter().find_map(|f| match f {
            Fault::FailAttempt {
                start,
                at_fraction,
                reason,
            } if *start == run.start && fraction >= *at_fraction => Some(reason.clone()),
            _ => None,
        });
        let interruption = self.config.faults.iter().find_map(|f| match f {
            Fault::Interrupt {
                start,
                at_fraction,
                reason,
            } if *start == run.start && fraction >= *at_fraction && !run.interrupted => {
                Some(reason.clone())
            }
            _ => None,
        });
        if let Some(reason) = failure {
            run.state = AttemptState::Failed { reason };
        } else if let Some(reason) = interruption {
            run.interrupted = true;
            run.state = AttemptState::Paused;
            run.pause_reason = reason;
        } else if run.elapsed >= duration {
            run.state = AttemptState::Succeeded;
        }
    }

    fn reachable(&self) -> bool {
        !self.forced_unreachable
            && self
                .unreachable_until
                .is_none_or(|until| self.clock >= until)
    }

    fn busy(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|r| matches!(r.state, AttemptState::Running | AttemptState::Paused))
    }

    fn current(&mut self, attempt: &AttemptId) -> Result<&mut Run, DriverError> {
        if !self.reachable() {
            return Err(DriverError::Unreachable);
        }
        match self.run.as_mut() {
            Some(run) if &run.id == attempt => Ok(run),
            _ => Err(DriverError::Refused("NoSuchAttempt".into())),
        }
    }
}

impl Driver for SimulatedMachine {
    fn describe(&self) -> Description {
        Description {
            driver_type: "simulator".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            integration: Integration::Controlled,
            operations: vec![
                Operation::Observe,
                Operation::Stage,
                Operation::Start,
                Operation::Pause,
                Operation::Resume,
                Operation::Cancel,
            ],
            execution: Execution::Onboard,
            start_confirmation: StartConfirmation::Confirmed,
            idempotent_start: true,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        if !self.reachable() {
            return Err(DriverError::Unreachable);
        }
        let phase = match self.run.as_ref().map(|r| &r.state) {
            Some(AttemptState::Running) => MachinePhase::Busy,
            Some(AttemptState::Paused) => MachinePhase::Paused,
            _ => MachinePhase::Idle,
        };
        let duration = self.config.attempt_duration;
        let attempt = self.run.as_ref().map(|r| AttemptObservation {
            id: r.id.clone(),
            state: r.state.clone(),
            progress: r.elapsed / duration,
            pause_reason: r.pause_reason.clone(),
        });
        Ok(Observation { phase, attempt })
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        if !self.reachable() {
            return Err(DriverError::Unreachable);
        }
        if !digest::matches(&input.bytes, &input.digest) {
            return Err(DriverError::DigestMismatch);
        }
        self.staged.insert(input.name.clone(), input.digest.clone());
        Ok(())
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        if !self.reachable() {
            return StartOutcome::Indeterminate;
        }
        if self.seen.contains(permit.attempt()) {
            return StartOutcome::Accepted;
        }
        if self.busy() {
            return StartOutcome::Rejected {
                reason: "MachineBusy".into(),
            };
        }
        if !self.staged.contains_key(input) {
            return StartOutcome::Rejected {
                reason: "InputRejected".into(),
            };
        }
        self.physical_starts += 1;
        self.seen.insert(permit.attempt().clone());
        self.run = Some(Run {
            id: permit.attempt().clone(),
            start: self.physical_starts,
            elapsed: 0.0,
            state: AttemptState::Running,
            pause_reason: None,
            interrupted: false,
        });
        let lost = self.config.faults.iter().find_map(|f| match f {
            Fault::LoseContactOnStart { start, for_seconds } if *start == self.physical_starts => {
                Some(*for_seconds)
            }
            _ => None,
        });
        match lost {
            Some(seconds) => {
                self.unreachable_until = Some(self.clock + seconds);
                StartOutcome::Indeterminate
            }
            None => StartOutcome::Accepted,
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        let run = self.current(attempt)?;
        if run.state == AttemptState::Running {
            run.state = AttemptState::Paused;
        }
        Ok(())
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        let run = self.current(attempt)?;
        if run.state == AttemptState::Paused {
            run.state = AttemptState::Running;
            run.pause_reason = None;
        }
        Ok(())
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        let run = self.current(attempt)?;
        if matches!(run.state, AttemptState::Running | AttemptState::Paused) {
            run.state = AttemptState::Cancelled;
        }
        Ok(())
    }
}
