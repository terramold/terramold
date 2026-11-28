//! Terramold driver for Klipper printers through the
//! [Moonraker](https://moonraker.readthedocs.io/) API.
//!
//! Each attempt prints its own copy of the input, named after the attempt
//! (see [`attempt_file`]). The driver can therefore tell which attempt the
//! printer is running, even after the agent restarts, and never sends a
//! second start for the same attempt.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub use terramold_driver_http::{
    HttpTransport, Transport, TransportError, attempt_file, attempt_from_file,
};
use terramold_driver_http::{split_path, staged_file};

const STATUS_QUERY: &str = "/printer/objects/query?webhooks&print_stats&virtual_sdcard";

/// Settings of a Moonraker driver.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MoonrakerConfig {
    /// The printer's safety limits. The driver checks every input against
    /// them again before uploading it and refuses inputs when they are not
    /// set.
    pub fdm_limits: Option<FdmLimits>,
}

/// A driver for one Klipper printer.
#[derive(Debug)]
pub struct MoonrakerDriver<T> {
    transport: T,
    config: MoonrakerConfig,
    staged: HashMap<String, String>,
    started: HashSet<AttemptId>,
}

/// The printer state reported by Moonraker.
struct Status {
    klippy: String,
    state: String,
    filename: String,
    progress: f64,
}

impl<T: Transport> MoonrakerDriver<T> {
    /// Creates a driver over a transport.
    pub fn new(transport: T, config: MoonrakerConfig) -> Self {
        Self {
            transport,
            config,
            staged: HashMap::new(),
            started: HashSet::new(),
        }
    }

    /// The transport.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The transport, mutably.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    fn status(&mut self) -> Result<Status, TransportError> {
        let body = self.transport.get(STATUS_QUERY)?;
        let value: Value = serde_json::from_slice(&body)
            .map_err(|e| TransportError::NoAnswer(format!("invalid status: {e}")))?;
        let status = &value["result"]["status"];
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        Ok(Status {
            klippy: text(&status["webhooks"]["state"]),
            state: text(&status["print_stats"]["state"]),
            filename: text(&status["print_stats"]["filename"]),
            progress: status["virtual_sdcard"]["progress"]
                .as_f64()
                .unwrap_or(0.0)
                .clamp(0.0, 1.0),
        })
    }

    /// Sends a pause, resume or cancel for the attempt the printer runs.
    fn control(&mut self, attempt: &AttemptId, action: &str) -> Result<(), DriverError> {
        let status = self.status().map_err(unreachable)?;
        if attempt_from_file(&status.filename).as_ref() != Some(attempt)
            || !matches!(status.state.as_str(), "printing" | "paused")
        {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        self.transport
            .post(&format!("/printer/print/{action}"), &json!({}))
            .map(|_| ())
            .map_err(|e| match e {
                TransportError::Status { message, .. } => DriverError::Refused(message),
                _ => DriverError::Unreachable,
            })
    }
}

impl<T: Transport> Driver for MoonrakerDriver<T> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "moonraker".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            integration: Integration::Controlled,
            operations: vec![
                Operation::Observe,
                Operation::Stage,
                Operation::Start,
                Operation::Pause,
                Operation::Resume,
                Operation::Cancel,
            ],
            execution: Execution::Onboard,
            start_confirmation: StartConfirmation::Confirmed,
            idempotent_start: true,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let status = self.status().map_err(unreachable)?;
        let phase = match (status.klippy.as_str(), status.state.as_str()) {
            ("ready", "printing") => MachinePhase::Busy,
            ("ready", "paused") => MachinePhase::Paused,
            ("ready", "error") | ("shutdown" | "error", _) => MachinePhase::Error,
            ("ready", "standby" | "complete" | "cancelled") => MachinePhase::Idle,
            _ => MachinePhase::Unknown,
        };
        let state = match status.state.as_str() {
            "printing" => Some(AttemptState::Running),
            "paused" => Some(AttemptState::Paused),
            "complete" => Some(AttemptState::Succeeded),
            "cancelled" => Some(AttemptState::Cancelled),
            "error" => Some(AttemptState::Failed {
                reason: "MachineError".into(),
            }),
            _ => None,
        };
        // Prints that Terramold did not start belong to someone else.
        let attempt = attempt_from_file(&status.filename)
            .zip(state)
            .map(|(id, state)| AttemptObservation {
                id,
                state,
                progress: status.progress,
                pause_reason: None,
            });
        Ok(Observation { phase, attempt })
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        if !digest::matches(&input.bytes, &input.digest) {
            return Err(DriverError::DigestMismatch);
        }
        let limits = self
            .config
            .fdm_limits
            .ok_or_else(|| DriverError::Refused("MissingLimits".into()))?;
        let peaks = scan_gcode(&String::from_utf8_lossy(&input.bytes));
        if let Err(violations) = limits.check(&peaks) {
            return Err(DriverError::Refused(format!(
                "LimitExceeded: {violations:?}"
            )));
        }

        let path = staged_file(&input.digest);
        let (directory, file) = split_path(&path);
        self.transport
            .upload(
                "/server/files/upload",
                &[("root", "gcodes"), ("path", directory)],
                file,
                &input.bytes,
            )
            .map_err(unreachable)?;
        // Read the file back: what the printer will run must match the digest.
        let stored = self
            .transport
            .get(&format!("/server/files/gcodes/{path}"))
            .map_err(unreachable)?;
        if !digest::matches(&stored, &input.digest) {
            return Err(DriverError::DigestMismatch);
        }
        self.staged.insert(input.name.clone(), path);
        Ok(())
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        let attempt = permit.attempt();
        if self.started.contains(attempt) {
            return StartOutcome::Accepted;
        }
        let rejected = |reason: &str| StartOutcome::Rejected {
            reason: reason.to_owned(),
        };
        let file = attempt_file(attempt);

        // Nothing has been sent yet, so any failure here had no effect.
        let Ok(status) = self.status() else {
            return rejected("Unreachable");
        };
        if status.filename == file && status.state != "standby" {
            // This attempt already began, perhaps before the agent restarted.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        if status.klippy != "ready" {
            return rejected("MachineNotReady");
        }
        if matches!(status.state.as_str(), "printing" | "paused") {
            return rejected("MachineBusy");
        }
        let Some(source) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        let copy =
            json!({ "source": format!("gcodes/{source}"), "dest": format!("gcodes/{file}") });
        if self.transport.post("/server/files/copy", &copy).is_err() {
            return rejected("InputRejected");
        }

        // The only request that makes the printer move.
        match self
            .transport
            .post("/printer/print/start", &json!({ "filename": file }))
        {
            Ok(_) => {
                self.started.insert(attempt.clone());
                StartOutcome::Accepted
            }
            Err(TransportError::NotDelivered(_)) => rejected("Unreachable"),
            Err(TransportError::Status { code, .. }) if (400..500).contains(&code) => {
                rejected("MachineRefused")
            }
            Err(_) => {
                // The printer may have started: the next observation tells.
                self.started.insert(attempt.clone());
                StartOutcome::Indeterminate
            }
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "pause")
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "resume")
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "cancel")
    }
}

fn unreachable(error: TransportError) -> DriverError {
    match error {
        TransportError::Status { code, message } if code < 500 => DriverError::Refused(message),
        _ => DriverError::Unreachable,
    }
}
