//! Start permits.
//!
//! A [`StartPermit`] can only be obtained through [`StartPermit::authorize`],
//! which checks the lease and every precondition. Driver operations that start
//! physical work take a permit, so code that skips the checks does not
//! compile.

use crate::{AttemptId, Conditions, Lease};

/// Why an attempt may not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// Nobody holds the machine's lease.
    NoLease,
    /// Another Job holds the lease.
    LeaseHeldByOther(String),
    /// These preconditions are not `True`.
    Unmet(Vec<String>),
}

/// Proof that an attempt may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartPermit {
    attempt: AttemptId,
    job: String,
    machine: String,
}

impl StartPermit {
    /// Grants a permit if `job` holds `lease` and every condition type in
    /// `required` is `True` in `conditions`.
    pub fn authorize(
        lease: Option<&Lease>,
        job: &str,
        machine: &str,
        required: &[&str],
        conditions: &Conditions,
        attempt: AttemptId,
    ) -> Result<Self, Blocked> {
        match lease {
            None => return Err(Blocked::NoLease),
            Some(l) if l.job != job => return Err(Blocked::LeaseHeldByOther(l.job.clone())),
            Some(_) => {}
        }
        let unmet: Vec<String> = required
            .iter()
            .filter(|kind| !conditions.is_true(kind))
            .map(|kind| (*kind).to_owned())
            .collect();
        if !unmet.is_empty() {
            return Err(Blocked::Unmet(unmet));
        }
        Ok(Self {
            attempt,
            job: job.to_owned(),
            machine: machine.to_owned(),
        })
    }

    /// The attempt the permit is for.
    pub fn attempt(&self) -> &AttemptId {
        &self.attempt
    }

    /// The Job the permit is for.
    pub fn job(&self) -> &str {
        &self.job
    }

    /// The machine the permit is for.
    pub fn machine(&self) -> &str {
        &self.machine
    }
}
