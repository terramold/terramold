//! Machines as the agent sees them.

use serde::{Deserialize, Serialize};

use crate::Conditions;
use crate::fdm::FdmLimits;
use crate::loadout::Loadout;

/// How far the agent can act on a machine. See ADR 0002.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Integration {
    /// The agent submits, observes and controls work.
    Controlled,
    /// The agent observes; a person starts and stops work.
    Observed,
    /// The agent only creates operator tasks.
    Manual,
}

/// The phase of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MachinePhase {
    /// The driver cannot reach the machine.
    Offline,
    /// Reachable and not executing an attempt.
    Idle,
    /// Executing an attempt.
    Busy,
    /// An attempt is paused.
    Paused,
    /// The machine reports a fault.
    Error,
    /// Taken out of service by an operator.
    Maintenance,
    /// The driver cannot determine the phase.
    Unknown,
}

/// Who removes finished parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartRemoval {
    /// A person, so the plate must be confirmed clear before each attempt.
    #[default]
    Operator,
    /// The machine itself.
    Automatic,
}

/// The exclusive reservation of a machine for one Job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    /// Who holds the lease, such as `agent/print-farm`.
    pub holder: String,
    /// The Job it is held for.
    pub job: String,
}

/// The observed state of a machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineStatus {
    /// Current phase.
    pub phase: MachinePhase,
    /// Current conditions, such as `BuildPlateClear`.
    pub conditions: Conditions,
    /// The current lease, if any.
    pub lease: Option<Lease>,
}

/// A physical production resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    /// Unique name within the site.
    pub name: String,
    /// The integration level the owner intends.
    pub integration: Integration,
    /// Whether attempts may run with no operator present.
    pub unattended: bool,
    /// Who removes finished parts.
    pub part_removal: PartRemoval,
    /// Safety limits of the FDM profile, if the machine prints FDM.
    pub fdm_limits: Option<FdmLimits>,
    /// What it has loaded, as its driver or an operator says.
    #[serde(default)]
    pub loadout: Loadout,
    /// Observed state, written by the agent.
    pub status: MachineStatus,
}

impl Machine {
    /// Creates a controlled machine that requires supervision, with an
    /// unknown phase and no conditions.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            integration: Integration::Controlled,
            unattended: false,
            part_removal: PartRemoval::Operator,
            fdm_limits: None,
            loadout: Loadout::default(),
            status: MachineStatus {
                phase: MachinePhase::Unknown,
                conditions: Conditions::default(),
                lease: None,
            },
        }
    }

    /// Condition types that must be true before any attempt starts on this
    /// machine, before the Job adds its own.
    pub fn default_preconditions(&self) -> Vec<&'static str> {
        let mut required = Vec::new();
        if self.part_removal == PartRemoval::Operator {
            required.push("BuildPlateClear");
        }
        if !self.unattended {
            required.push("OperatorPresent");
        }
        required
    }
}
