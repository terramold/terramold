//! The Terramold agent.
//!
//! A [`Site`] schedules Jobs on a machine and executes them under the rules of
//! the specification: configuration is reconciled continuously, while every
//! attempt starts at most once, only with the machine's lease and confirmed
//! preconditions, and never again when its outcome is unknown (ADR 0001).
//! Inputs that would exceed the machine's safety limits are rejected before
//! they reach it (ADR 0004).

mod site;

pub use site::{AgentConfig, Interruption, OperatorError, Resolution, Site, SubmitError};
