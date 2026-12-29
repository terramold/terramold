//! Commands people send from far away through terramold.com (communities
//! ADR 032): pause, resume or cancel the job a machine runs. The agent
//! decides: a remote person acts as the requester, so a pause the machine
//! or the agent made still needs someone at the machine (spec ADR 0007),
//! and the person at this computer can turn remote control off.

use serde::Deserialize;
use terramold_agent::OperatorError;
use terramold_driver::Driver;
use terramold_model::{Actor, JobPhase};

use crate::workshop::Workshop;

/// What a command asks of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteKind {
    /// Pause the running job.
    Pause,
    /// Resume a job someone paused.
    Resume,
    /// Cancel the job.
    Cancel,
}

/// A command a person sent.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteCommand {
    /// Its id, to answer it.
    pub id: String,
    /// What it asks.
    pub kind: RemoteKind,
    /// The machine's key, as the site knows it.
    pub machine: String,
    /// The job the person saw, or none for whatever runs now.
    #[serde(default)]
    pub job: Option<String>,
}

/// What the agent did with a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Done as asked.
    Done,
    /// Not done, on purpose, and why, for people.
    Refused(String),
    /// Tried, but the machine did not do it, and why.
    Failed(String),
}

impl Outcome {
    /// The state as terramold.com takes it.
    pub fn state(&self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Refused(_) => "refused",
            Outcome::Failed(_) => "failed",
        }
    }

    /// The message for people.
    pub fn message(&self) -> &str {
        match self {
            Outcome::Done => "",
            Outcome::Refused(m) | Outcome::Failed(m) => m,
        }
    }
}

fn refused(message: &str) -> Outcome {
    Outcome::Refused(message.to_owned())
}

/// Carries out `command` on the workshop's machines. `allowed` is whether
/// remote control is on at this computer.
pub fn carry_out<D: Driver>(
    workshop: &mut Workshop<D>,
    command: &RemoteCommand,
    allowed: bool,
) -> Outcome {
    if !allowed {
        return refused("Remote control is turned off on this computer.");
    }
    let Some(station) = workshop
        .stations_mut()
        .iter_mut()
        .find(|s| s.name() == command.machine)
    else {
        return refused("This computer no longer has that machine.");
    };
    let Some(job) = station
        .site
        .jobs()
        .find(|j| !j.status.phase.is_terminal())
        .map(|j| (j.name.clone(), j.status.phase))
    else {
        return refused("The machine is not making anything now.");
    };
    let (name, phase) = job;
    if command.job.as_ref().is_some_and(|wanted| *wanted != name) {
        return refused("The machine moved on to another job. Look again before you try.");
    }
    let result = match command.kind {
        RemoteKind::Pause if phase == JobPhase::Paused => return Outcome::Done,
        RemoteKind::Pause => station.site.pause(&name, Actor::Requester),
        RemoteKind::Resume if phase == JobPhase::Running => return Outcome::Done,
        RemoteKind::Resume => station.site.resume(&name, Actor::Requester),
        RemoteKind::Cancel => station.site.cancel(&name, Actor::Requester),
    };
    match result {
        Ok(()) => Outcome::Done,
        Err(OperatorError::Interrupted) => {
            refused("The machine paused itself: someone must look at it before it goes on.")
        }
        Err(OperatorError::NotActive) => refused("The job is not running or paused now."),
        Err(OperatorError::Illegal(_) | OperatorError::NotAnOperator) => {
            refused("Only someone at the machine can do this now.")
        }
        Err(OperatorError::Refused(reason)) => {
            Outcome::Failed(format!("The machine refused: {reason}"))
        }
        Err(other) => Outcome::Failed(other.to_string()),
    }
}

/// What the long poll answered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Poll {
    /// Commands to carry out, oldest first.
    pub commands: Vec<RemoteCommand>,
    /// Batches or tasks changed: fetch the work now.
    pub work: bool,
    /// Someone has the workshop open: report often.
    pub watched: bool,
    /// Ids of commands this agent does not know, to refuse.
    pub unknown: Vec<String>,
}
