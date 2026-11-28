//! The normative Job state machine.
//!
//! [`TRANSITIONS`] mirrors `job-lifecycle.json` in the specification. A test
//! keeps the two identical.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::JobPhase;

/// Who triggers a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Actor {
    /// The agent at the machine's site.
    Agent,
    /// The driver reporting what the machine does.
    Driver,
    /// A person working at the site.
    Operator,
    /// The person or system that created the Job.
    Requester,
}

impl Actor {
    /// Every actor.
    pub const ALL: [Actor; 4] = [
        Actor::Agent,
        Actor::Driver,
        Actor::Operator,
        Actor::Requester,
    ];

    /// The name used by the specification.
    pub fn as_str(self) -> &'static str {
        match self {
            Actor::Agent => "agent",
            Actor::Driver => "driver",
            Actor::Operator => "operator",
            Actor::Requester => "requester",
        }
    }
}

/// What must hold before a transition may happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Requirement {
    /// The Job holds the machine's lease.
    Lease,
    /// Every precondition of the attempt is true.
    Preconditions,
}

impl Requirement {
    /// The name used by the specification.
    pub fn as_str(self) -> &'static str {
        match self {
            Requirement::Lease => "lease",
            Requirement::Preconditions => "preconditions",
        }
    }
}

/// One allowed change of Job phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    /// Phase before the change.
    pub from: JobPhase,
    /// Phase after the change.
    pub to: JobPhase,
    /// Actors allowed to trigger it.
    pub by: &'static [Actor],
    /// What must hold before it happens.
    pub requires: &'static [Requirement],
}

/// A phase change that the lifecycle does not allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{actor:?} cannot move a job from {from:?} to {to:?}")]
pub struct IllegalTransition {
    /// Phase before the attempted change.
    pub from: JobPhase,
    /// Requested phase.
    pub to: JobPhase,
    /// Who attempted it.
    pub actor: Actor,
}

use Actor::{Agent, Driver, Operator, Requester};
use JobPhase::*;

const fn t(
    from: JobPhase,
    to: JobPhase,
    by: &'static [Actor],
    requires: &'static [Requirement],
) -> Transition {
    Transition {
        from,
        to,
        by,
        requires,
    }
}

/// Every allowed transition, in the order of the specification.
pub const TRANSITIONS: &[Transition] = &[
    t(Pending, Scheduled, &[Agent], &[Requirement::Lease]),
    t(Pending, Cancelled, &[Requester, Operator], &[]),
    t(Scheduled, Pending, &[Agent], &[]),
    t(
        Scheduled,
        Starting,
        &[Agent],
        &[Requirement::Lease, Requirement::Preconditions],
    ),
    t(Scheduled, Cancelled, &[Requester, Operator], &[]),
    t(Starting, Running, &[Driver], &[]),
    t(Starting, Pending, &[Agent], &[]),
    t(Starting, Failed, &[Driver, Agent], &[]),
    t(Starting, Unknown, &[Agent], &[]),
    t(Running, Paused, &[Driver], &[]),
    t(Running, Succeeded, &[Driver, Operator], &[]),
    t(Running, Failed, &[Driver, Operator], &[]),
    t(Running, Pending, &[Agent], &[]),
    t(Running, Cancelled, &[Driver, Operator], &[]),
    t(Running, Unknown, &[Agent], &[]),
    t(Paused, Running, &[Driver], &[]),
    t(Paused, Failed, &[Driver, Operator], &[]),
    t(Paused, Pending, &[Agent], &[]),
    t(Paused, Cancelled, &[Driver, Operator], &[]),
    t(Paused, Unknown, &[Agent], &[]),
    t(Unknown, Running, &[Driver], &[]),
    t(Unknown, Paused, &[Driver], &[]),
    t(Unknown, Succeeded, &[Driver, Operator], &[]),
    t(Unknown, Failed, &[Driver, Operator], &[]),
    t(Unknown, Cancelled, &[Operator], &[]),
    t(Unknown, Pending, &[Operator], &[]),
];

/// Returns the transition from `from` to `to`, if the lifecycle defines one.
pub fn find(from: JobPhase, to: JobPhase) -> Option<&'static Transition> {
    TRANSITIONS.iter().find(|t| t.from == from && t.to == to)
}

/// Checks that `actor` may move a Job from `from` to `to`.
pub fn check(from: JobPhase, to: JobPhase, actor: Actor) -> Result<(), IllegalTransition> {
    match find(from, to) {
        Some(t) if t.by.contains(&actor) => Ok(()),
        _ => Err(IllegalTransition { from, to, actor }),
    }
}
