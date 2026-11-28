//! Who may do what: principals, roles and the owner's autonomy policy.
//!
//! This implements ADR 0006 of the specification. Every client acts as a
//! [`Principal`] with roles. The site owner's [`Policy`] decides, for
//! automated principals, whether an action is allowed, needs a person to
//! confirm it, or is forbidden. A few rules hold whatever the policy says.

use serde::Serialize;
use terramold_agent::Resolution;
use terramold_model::TaskKind;

/// A role a principal holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Reads state.
    Observer,
    /// Creates and cancels Jobs.
    Requester,
    /// Acts on operator tasks and Jobs whose outcome is unknown.
    Operator,
}

/// Someone or something that acts on a site and is accountable for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    /// The name recorded with every change.
    pub name: String,
    /// Whether the principal is an AI agent or other automated client.
    pub automated: bool,
    /// The roles it holds.
    pub roles: Vec<Role>,
}

impl Principal {
    /// An AI agent or other automated client.
    pub fn automated(name: &str, roles: &[Role]) -> Self {
        Self {
            name: name.to_owned(),
            automated: true,
            roles: roles.to_vec(),
        }
    }

    /// A person.
    pub fn person(name: &str, roles: &[Role]) -> Self {
        Self {
            name: name.to_owned(),
            automated: false,
            roles: roles.to_vec(),
        }
    }

    /// Whether the principal holds a role.
    pub fn has(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }
}

/// What a principal wants to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Read machines, Jobs, tasks or approvals.
    Observe,
    /// Create a Job.
    SubmitJob,
    /// Cancel a Job.
    CancelJob,
    /// Complete an operator task of this kind.
    CompleteTask(TaskKind),
    /// Resolve a Job whose outcome is unknown.
    ResolveUnknown(Resolution),
}

impl Action {
    fn role(self) -> Role {
        match self {
            Action::Observe => Role::Observer,
            Action::SubmitJob | Action::CancelJob => Role::Requester,
            Action::CompleteTask(_) | Action::ResolveUnknown(_) => Role::Operator,
        }
    }
}

/// The answer to whether an action may happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Decision {
    /// It happens now.
    Allow,
    /// It waits until a person confirms it.
    Confirm,
    /// It never happens.
    Forbid,
}

/// The site owner's autonomy policy for automated principals.
///
/// People are bound only by their roles. Automated principals are also bound
/// by these settings and by rules that no policy can relax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Creating a Job. Work it describes may start without anyone watching,
    /// so the default asks for confirmation.
    pub submit_job: Decision,
    /// Cancelling a Job. It moves the machine toward a safer state, so the
    /// default allows it.
    pub cancel_job: Decision,
    /// Completing an operator task that does not need a person.
    pub complete_task: Decision,
    /// Resolving a Job whose outcome is unknown.
    pub resolve_unknown: Decision,
}

impl Default for Policy {
    /// The default of ADR 0006: anything with a physical effect is
    /// confirmed by a person, and cancelling is allowed.
    fn default() -> Self {
        Self {
            submit_job: Decision::Confirm,
            cancel_job: Decision::Allow,
            complete_task: Decision::Confirm,
            resolve_unknown: Decision::Confirm,
        }
    }
}

impl Policy {
    /// The most autonomy an owner can give. The rules that no policy can
    /// relax still apply.
    pub fn allow_all() -> Self {
        Self {
            submit_job: Decision::Allow,
            cancel_job: Decision::Allow,
            complete_task: Decision::Allow,
            resolve_unknown: Decision::Allow,
        }
    }

    /// Decides whether a principal may take an action.
    pub fn decide(&self, principal: &Principal, action: &Action) -> Decision {
        if !principal.has(action.role()) {
            return Decision::Forbid;
        }
        if !principal.automated {
            return Decision::Allow;
        }
        match *action {
            Action::Observe => Decision::Allow,
            Action::SubmitJob => self.submit_job,
            Action::CancelJob => self.cancel_job,
            // Only a person can check these facts at the machine.
            Action::CompleteTask(kind) if kind.requires_a_person() => Decision::Forbid,
            Action::CompleteTask(_) => self.complete_task,
            // Releasing a Job for a new attempt could start the same work
            // twice if the first attempt did run.
            Action::ResolveUnknown(Resolution::NoPhysicalEffect) => Decision::Forbid,
            Action::ResolveUnknown(_) => self.resolve_unknown,
        }
    }
}
