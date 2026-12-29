//! Driver interface between a Terramold agent and its machines.
//!
//! This crate implements section 5 of the specification. A driver translates
//! these operations into a machine's native interface.

use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase};
use thiserror::Error;

/// A driver operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Stream status and progress.
    Observe,
    /// Transfer a production input to the machine.
    Stage,
    /// Start an attempt.
    Start,
    /// Pause the current attempt.
    Pause,
    /// Resume the paused attempt.
    Resume,
    /// Stop the current attempt.
    Cancel,
}

/// Where the production input runs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Execution {
    /// The machine stores the input and runs it on its own.
    Onboard,
    /// The driver feeds commands while the attempt runs.
    Streamed,
}

/// Whether the driver can observe that an attempt began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartConfirmation {
    /// The driver sees the machine begin the attempt.
    Confirmed,
    /// The driver cannot tell; an operator must confirm.
    Unconfirmed,
}

/// What a driver can do, as returned by `Describe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    /// The driver type, such as `moonraker`.
    pub driver_type: String,
    /// The driver version.
    pub version: String,
    /// The effective integration level.
    pub integration: Integration,
    /// Operations supported at that level.
    pub operations: Vec<Operation>,
    /// Where the input runs from.
    pub execution: Execution,
    /// Whether starts can be confirmed.
    pub start_confirmation: StartConfirmation,
    /// Whether the machine ignores a second start for the same attempt.
    pub idempotent_start: bool,
}

/// The state of an attempt as the machine reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptState {
    /// Executing.
    Running,
    /// Paused.
    Paused,
    /// Completed.
    Succeeded,
    /// Failed, with a reason such as `AdhesionFailure`.
    Failed {
        /// Why it failed.
        reason: String,
    },
    /// Stopped.
    Cancelled,
}

/// The latest known attempt on the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptObservation {
    /// Which attempt.
    pub id: AttemptId,
    /// Its state.
    pub state: AttemptState,
    /// Its progress, between 0 and 1.
    pub progress: f64,
    /// Why the machine paused it, when it is paused and the machine says,
    /// such as `MaterialRunout`.
    pub pause_reason: Option<String>,
}

/// One observation of a machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    /// The machine phase.
    pub phase: MachinePhase,
    /// The latest attempt the machine knows about.
    pub attempt: Option<AttemptObservation>,
}

/// A production input ready to transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedInput {
    /// Name of the input within the Job.
    pub name: String,
    /// Its `sha256:` digest.
    pub digest: String,
    /// Its content.
    pub bytes: Vec<u8>,
}

/// The result of a start, as defined in section 5.2.2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// The machine began the attempt.
    Accepted,
    /// The machine did not begin, and nothing physical happened.
    Rejected {
        /// Why, such as `MachineBusy`.
        reason: String,
    },
    /// The driver cannot tell whether the machine began.
    Indeterminate,
}

/// A driver operation that failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DriverError {
    /// The machine cannot be reached.
    #[error("the machine cannot be reached")]
    Unreachable,
    /// The operation is not supported at the effective integration level.
    #[error("operation {0:?} is not supported")]
    Unsupported(Operation),
    /// The input does not match its digest.
    #[error("the input does not match its digest")]
    DigestMismatch,
    /// The machine refused the operation.
    #[error("the machine refused the operation: {0}")]
    Refused(String),
}

/// A driver for one machine.
///
/// Implementations MUST enforce the machine's safety limits again and MUST
/// NOT override local safety controls.
pub trait Driver {
    /// Describes the driver and what it can do now.
    fn describe(&self) -> Description;

    /// Observes the machine.
    fn observe(&mut self) -> Result<Observation, DriverError>;

    /// Transfers an input to the machine and verifies its digest.
    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError>;

    /// Starts the attempt named by `permit` with a staged input. The agent
    /// calls it at most once per attempt.
    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome;

    /// Pauses the current attempt.
    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError>;

    /// Resumes the paused attempt.
    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError>;

    /// Stops the current attempt.
    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError>;
}

/// A boxed driver drives like the driver inside, so a site can hold
/// machines of different kinds.
impl<D: Driver + ?Sized> Driver for Box<D> {
    fn describe(&self) -> Description {
        (**self).describe()
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        (**self).observe()
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        (**self).stage(input)
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        (**self).start(permit, input)
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        (**self).pause(attempt)
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        (**self).resume(attempt)
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        (**self).cancel(attempt)
    }
}
