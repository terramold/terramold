//! JSON forms of the driver interface, shared by the adapter and the
//! driver that talks to it.

use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Execution, Observation, Operation,
    StartConfirmation, StartOutcome,
};
use terramold_model::{AttemptId, Integration, MachinePhase};

fn name<T: std::fmt::Debug>(value: T) -> String {
    format!("{value:?}")
}

/// A description as JSON.
pub fn description(d: &Description) -> Value {
    json!({
        "driverType": d.driver_type,
        "version": d.version,
        "integration": name(d.integration),
        "operations": d.operations.iter().map(|o| name(*o)).collect::<Vec<_>>(),
        "execution": name(d.execution),
        "startConfirmation": name(d.start_confirmation),
        "idempotentStart": d.idempotent_start,
    })
}

fn str_of<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key].as_str().ok_or_else(|| format!("{key} is missing"))
}

fn integration(s: &str) -> Result<Integration, String> {
    match s {
        "Controlled" => Ok(Integration::Controlled),
        "Observed" => Ok(Integration::Observed),
        "Manual" => Ok(Integration::Manual),
        other => Err(format!("unknown integration {other}")),
    }
}

fn operation(s: &str) -> Result<Operation, String> {
    Ok(match s {
        "Observe" => Operation::Observe,
        "Stage" => Operation::Stage,
        "Start" => Operation::Start,
        "Pause" => Operation::Pause,
        "Resume" => Operation::Resume,
        "Cancel" => Operation::Cancel,
        other => return Err(format!("unknown operation {other}")),
    })
}

/// Reads a description.
pub fn parse_description(v: &Value) -> Result<Description, String> {
    Ok(Description {
        driver_type: str_of(v, "driverType")?.to_owned(),
        version: str_of(v, "version")?.to_owned(),
        integration: integration(str_of(v, "integration")?)?,
        operations: v["operations"]
            .as_array()
            .ok_or("operations is missing")?
            .iter()
            .map(|o| operation(o.as_str().unwrap_or_default()))
            .collect::<Result<_, _>>()?,
        execution: match str_of(v, "execution")? {
            "Onboard" => Execution::Onboard,
            "Streamed" => Execution::Streamed,
            other => return Err(format!("unknown execution {other}")),
        },
        start_confirmation: match str_of(v, "startConfirmation")? {
            "Confirmed" => StartConfirmation::Confirmed,
            "Unconfirmed" => StartConfirmation::Unconfirmed,
            other => return Err(format!("unknown start confirmation {other}")),
        },
        idempotent_start: v["idempotentStart"].as_bool().unwrap_or(false),
    })
}

fn phase(s: &str) -> Result<MachinePhase, String> {
    Ok(match s {
        "Offline" => MachinePhase::Offline,
        "Idle" => MachinePhase::Idle,
        "Busy" => MachinePhase::Busy,
        "Paused" => MachinePhase::Paused,
        "Error" => MachinePhase::Error,
        "Maintenance" => MachinePhase::Maintenance,
        "Unknown" => MachinePhase::Unknown,
        other => return Err(format!("unknown phase {other}")),
    })
}

/// An observation as JSON.
pub fn observation(o: &Observation) -> Value {
    let attempt = o.attempt.as_ref().map(|a| {
        let (state, reason) = match &a.state {
            AttemptState::Failed { reason } => ("Failed", Some(reason.clone())),
            other => (state_name(other), None),
        };
        json!({
            "id": a.id.as_str(),
            "state": state,
            "reason": reason,
            "progress": a.progress,
            "pauseReason": a.pause_reason,
        })
    });
    json!({ "phase": name(o.phase), "attempt": attempt })
}

fn state_name(s: &AttemptState) -> &'static str {
    match s {
        AttemptState::Running => "Running",
        AttemptState::Paused => "Paused",
        AttemptState::Succeeded => "Succeeded",
        AttemptState::Failed { .. } => "Failed",
        AttemptState::Cancelled => "Cancelled",
    }
}

/// Reads an observation.
pub fn parse_observation(v: &Value) -> Result<Observation, String> {
    let attempt = match &v["attempt"] {
        Value::Null => None,
        a => Some(AttemptObservation {
            id: AttemptId::from(str_of(a, "id")?),
            state: match str_of(a, "state")? {
                "Running" => AttemptState::Running,
                "Paused" => AttemptState::Paused,
                "Succeeded" => AttemptState::Succeeded,
                "Cancelled" => AttemptState::Cancelled,
                "Failed" => AttemptState::Failed {
                    reason: a["reason"].as_str().unwrap_or("MachineFault").to_owned(),
                },
                other => return Err(format!("unknown attempt state {other}")),
            },
            progress: a["progress"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
            pause_reason: a["pauseReason"].as_str().map(str::to_owned),
        }),
    };
    Ok(Observation {
        phase: phase(str_of(v, "phase")?)?,
        attempt,
    })
}

/// A start outcome as JSON.
pub fn outcome(o: &StartOutcome) -> Value {
    match o {
        StartOutcome::Accepted => json!({ "outcome": "Accepted" }),
        StartOutcome::Rejected { reason } => json!({ "outcome": "Rejected", "reason": reason }),
        StartOutcome::Indeterminate => json!({ "outcome": "Indeterminate" }),
    }
}

/// Reads a start outcome. Anything unreadable is indeterminate, because the
/// machine may have begun.
pub fn parse_outcome(v: &Value) -> StartOutcome {
    match v["outcome"].as_str() {
        Some("Accepted") => StartOutcome::Accepted,
        Some("Rejected") => StartOutcome::Rejected {
            reason: v["reason"].as_str().unwrap_or("Rejected").to_owned(),
        },
        _ => StartOutcome::Indeterminate,
    }
}
