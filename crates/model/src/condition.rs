//! Conditions: typed observations about a resource.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The status of a condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ConditionStatus {
    /// The condition holds.
    True,
    /// The condition does not hold.
    False,
    /// Nobody knows. A condition that was never reported is `Unknown`.
    #[default]
    Unknown,
}

/// The conditions of one resource, by type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conditions(BTreeMap<String, ConditionStatus>);

impl Conditions {
    /// Sets the status of a condition type.
    pub fn set(&mut self, kind: &str, status: ConditionStatus) {
        self.0.insert(kind.to_owned(), status);
    }

    /// Returns the status of a condition type, `Unknown` if never set.
    pub fn get(&self, kind: &str) -> ConditionStatus {
        self.0.get(kind).copied().unwrap_or_default()
    }

    /// Whether the condition type is `True`.
    pub fn is_true(&self, kind: &str) -> bool {
        self.get(kind) == ConditionStatus::True
    }
}
