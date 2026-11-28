//! Work that a person must do at a machine.

use serde::{Deserialize, Serialize};

/// The kind of an operator task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskKind {
    /// Remove a finished or failed part and clear the build plate.
    RemovePart,
    /// Load a material.
    LoadMaterial,
    /// Be present at the machine for the whole attempt.
    ConfirmPresence,
    /// Start the work on a machine the agent cannot start.
    StartWork,
    /// Confirm how an attempt ended.
    ConfirmOutcome,
    /// Decide what happens to a Job the machine or the agent paused.
    ResolveInterruption,
    /// Swap the build plate or bed surface.
    ChangeBuildPlate,
    /// Fixture the stock and set the work origin.
    SetWorkOrigin,
    /// Wash, cure, remove supports or finish a part.
    PostProcess,
    /// Anything else.
    Custom,
}

impl TaskKind {
    /// The task that makes a precondition true.
    pub fn for_precondition(condition: &str) -> Self {
        match condition {
            "BuildPlateClear" => TaskKind::RemovePart,
            "OperatorPresent" => TaskKind::ConfirmPresence,
            "MaterialLoaded" => TaskKind::LoadMaterial,
            _ => TaskKind::Custom,
        }
    }

    /// Whether only a person may complete the task, because completing it
    /// asserts a physical fact that someone must check at the machine.
    /// Automated principals never complete these tasks (ADR 0006 of the
    /// specification). `Custom` tasks are treated as requiring a person
    /// because their meaning is unknown.
    pub fn requires_a_person(self) -> bool {
        !matches!(self, TaskKind::ConfirmOutcome)
    }
}

/// The phase of an operator task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskPhase {
    /// Waiting for an operator.
    Open,
    /// An operator took it.
    Acknowledged,
    /// Work has begun.
    InProgress,
    /// Done; its conditions are now true.
    Done,
    /// The operator declined it.
    Declined,
    /// Its deadline passed.
    Expired,
    /// It is no longer needed.
    Cancelled,
}

impl TaskPhase {
    /// Whether the task still needs an operator.
    pub fn is_open(self) -> bool {
        matches!(
            self,
            TaskPhase::Open | TaskPhase::Acknowledged | TaskPhase::InProgress
        )
    }
}

/// Work that a person must do at a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorTask {
    /// Unique name within the site.
    pub name: String,
    /// What to do.
    pub kind: TaskKind,
    /// Where to do it.
    pub machine: String,
    /// The Job it serves, if any.
    pub job: Option<String>,
    /// Condition types set to `True` on the machine when it is done.
    pub satisfies: Vec<String>,
    /// Current phase.
    pub phase: TaskPhase,
    /// How a finished task ended, such as `Resume` for an interruption.
    pub outcome: Option<String>,
}
