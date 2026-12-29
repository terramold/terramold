//! Resource model of the Terramold protocol.
//!
//! This crate implements the parts of the
//! [specification](https://github.com/terramold/spec) that every agent and
//! driver shares: the Job lifecycle, machines and their conditions, operator
//! tasks, start permits and the checks of the FDM profile.

pub mod condition;
pub mod digest;
pub mod fdm;
pub mod job;
pub mod lifecycle;
pub mod loadout;
pub mod machine;
pub mod permit;
pub mod task;

pub use condition::{ConditionStatus, Conditions};
pub use job::{
    Attempt, AttemptId, Control, Input, Job, JobPhase, JobStatus, Outcome, Pause, PauseSource,
    RetryPolicy,
};
pub use lifecycle::{Actor, IllegalTransition};
pub use machine::{Integration, Lease, Machine, MachinePhase, MachineStatus, PartRemoval};
pub use task::{OperatorTask, TaskKind, TaskPhase};
