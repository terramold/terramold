//! Model Context Protocol server for the Terramold agent.
//!
//! AI agents use this server as clients of the protocol, as ADR 0006 of the
//! specification decides. They can read machines, Jobs and operator tasks,
//! submit and cancel Jobs, and answer some operator tasks, always within the
//! site owner's [`policy::Policy`]. No tool starts work: starting stays behind
//! the agent's start permit.

pub mod policy;
mod server;
mod tools;

pub use server::{
    Approval, ApprovalError, ApprovalState, AuditEntry, LATEST_PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS, Server,
};
