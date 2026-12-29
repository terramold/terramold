//! Jobs and their attempts.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::lifecycle::{self, Actor, IllegalTransition};
use crate::loadout::MaterialNeed;

/// The phase of a Job. See `job-lifecycle.json` in the specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum JobPhase {
    /// Waiting for a machine.
    Pending,
    /// Holds a machine's lease; waiting for preconditions.
    Scheduled,
    /// The start was sent; waiting for confirmation.
    Starting,
    /// The machine executes the current attempt.
    Running,
    /// The current attempt is paused.
    Paused,
    /// The agent cannot tell what the machine is doing.
    Unknown,
    /// An attempt completed and its outcome was accepted.
    Succeeded,
    /// An attempt failed and no further attempt is allowed.
    Failed,
    /// The Job was cancelled.
    Cancelled,
}

impl JobPhase {
    /// Every phase.
    pub const ALL: [JobPhase; 9] = [
        JobPhase::Pending,
        JobPhase::Scheduled,
        JobPhase::Starting,
        JobPhase::Running,
        JobPhase::Paused,
        JobPhase::Unknown,
        JobPhase::Succeeded,
        JobPhase::Failed,
        JobPhase::Cancelled,
    ];

    /// Whether the phase is final.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JobPhase::Succeeded | JobPhase::Failed | JobPhase::Cancelled
        )
    }

    /// Whether an attempt may be executing on the machine in this phase.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            JobPhase::Starting | JobPhase::Running | JobPhase::Paused | JobPhase::Unknown
        )
    }

    /// The name used by the specification.
    pub fn as_str(self) -> &'static str {
        match self {
            JobPhase::Pending => "Pending",
            JobPhase::Scheduled => "Scheduled",
            JobPhase::Starting => "Starting",
            JobPhase::Running => "Running",
            JobPhase::Paused => "Paused",
            JobPhase::Unknown => "Unknown",
            JobPhase::Succeeded => "Succeeded",
            JobPhase::Failed => "Failed",
            JobPhase::Cancelled => "Cancelled",
        }
    }
}

/// The identifier of an attempt, also its idempotency key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AttemptId(String);

impl AttemptId {
    /// The identifier as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for AttemptId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for AttemptId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Display for AttemptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How an attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// The attempt completed.
    Succeeded,
    /// The attempt failed.
    Failed,
    /// The attempt was stopped.
    Cancelled,
}

/// One execution of a Job on one machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    /// Unique identifier and idempotency key.
    pub id: AttemptId,
    /// The machine that executes it.
    pub machine: String,
    /// When the start was sent, in agent seconds.
    pub start_time: Option<f64>,
    /// When it ended, in agent seconds.
    pub completion_time: Option<f64>,
    /// How it ended.
    pub outcome: Option<Outcome>,
    /// Why it ended that way.
    pub reason: Option<String>,
}

impl Attempt {
    /// Creates an attempt that has not started.
    pub fn new(id: AttemptId, machine: &str) -> Self {
        Self {
            id,
            machine: machine.to_owned(),
            start_time: None,
            completion_time: None,
            outcome: None,
            reason: None,
        }
    }
}

/// A production input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    /// Name of the input within the Job.
    pub name: String,
    /// Where to fetch it.
    pub uri: String,
    /// Its `sha256:` digest.
    pub digest: String,
    /// Its media type, such as `text/x-gcode`.
    pub media_type: String,
}

impl Input {
    /// Creates an input.
    pub fn new(name: &str, uri: &str, digest: &str, media_type: &str) -> Self {
        Self {
            name: name.to_owned(),
            uri: uri.to_owned(),
            digest: digest.to_owned(),
            media_type: media_type.to_owned(),
        }
    }
}

/// When a failed attempt may be followed by a new one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryPolicy {
    /// Maximum number of attempts, at least 1.
    pub max_attempts: u32,
    /// Failure reasons that allow a new attempt.
    pub retry_on: Vec<String>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            retry_on: Vec::new(),
        }
    }
}

/// What the requester wants to happen to the Job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Control {
    /// Run the Job.
    #[default]
    Run,
    /// Pause the current attempt.
    Pause,
    /// Cancel the Job.
    Cancel,
}

/// Who paused an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauseSource {
    /// The requester asked for the pause.
    Requester,
    /// An operator paused it.
    Operator,
    /// The agent paused it, for example for safety.
    Agent,
    /// The machine paused on its own.
    Machine,
}

impl PauseSource {
    /// Whether the pause is an interruption that only an operator can end
    /// (ADR 0007 of the specification).
    pub fn is_interruption(self) -> bool {
        matches!(self, PauseSource::Agent | PauseSource::Machine)
    }
}

/// Why the current attempt of a Job is paused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pause {
    /// Who paused it.
    pub source: PauseSource,
    /// Why, such as `Requested` or `MaterialRunout`.
    pub reason: String,
    /// A message for people.
    pub message: Option<String>,
    /// When the pause began, in agent seconds.
    pub since: f64,
}

/// The observed state of a Job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatus {
    /// Current phase.
    pub phase: JobPhase,
    /// Every attempt, oldest first.
    pub attempts: Vec<Attempt>,
    /// Progress of the current attempt, between 0 and 1.
    pub progress: Option<f64>,
    /// Why the current attempt is paused, while the Job is `Paused`.
    pub pause: Option<Pause>,
    /// When the Job reached a terminal phase.
    pub completion_time: Option<f64>,
}

/// A request for one unit of physical work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    /// Unique name within the site.
    pub name: String,
    /// The process profile of the work, such as `fdm`.
    pub process: String,
    /// The production input.
    pub input: Input,
    /// Extra condition types that must be true before an attempt starts.
    pub preconditions: Vec<String>,
    /// Materials the machine must have loaded, one entry per material.
    #[serde(default)]
    pub materials: Vec<MaterialNeed>,
    /// When a failed attempt may be followed by a new one.
    pub retry_policy: RetryPolicy,
    /// What the requester wants to happen.
    pub control: Control,
    /// Observed state, written by the agent.
    pub status: JobStatus,
}

impl Job {
    /// Creates a pending Job.
    pub fn new(name: &str, process: &str, input: Input) -> Self {
        Self {
            name: name.to_owned(),
            process: process.to_owned(),
            input,
            preconditions: Vec::new(),
            materials: Vec::new(),
            retry_policy: RetryPolicy::default(),
            control: Control::Run,
            status: JobStatus {
                phase: JobPhase::Pending,
                attempts: Vec::new(),
                progress: None,
                pause: None,
                completion_time: None,
            },
        }
    }

    /// Moves the Job to `to` if `actor` is allowed to; otherwise leaves it
    /// unchanged.
    pub fn transition(&mut self, to: JobPhase, actor: Actor) -> Result<(), IllegalTransition> {
        lifecycle::check(self.status.phase, to, actor)?;
        self.status.phase = to;
        Ok(())
    }

    /// The most recent attempt.
    pub fn current_attempt(&self) -> Option<&Attempt> {
        self.status.attempts.last()
    }

    /// The most recent attempt, mutably.
    pub fn current_attempt_mut(&mut self) -> Option<&mut Attempt> {
        self.status.attempts.last_mut()
    }

    /// Whether a failure with `reason` allows a new attempt.
    pub fn may_retry(&self, reason: &str) -> bool {
        let used = u32::try_from(self.status.attempts.len()).unwrap_or(u32::MAX);
        used < self.retry_policy.max_attempts
            && self.retry_policy.retry_on.iter().any(|r| r == reason)
    }
}
