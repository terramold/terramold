//! Terramold driver for Prusa printers through
//! [PrusaLink](https://github.com/prusa3d/Prusa-Link-Web), its local HTTP
//! API (`/api/v1`).
//!
//! Each attempt prints its own file, named after the attempt (see
//! [`terramold_driver_http::attempt_file`]). The file is uploaded at the
//! start with `Print-After-Upload` off, read back and checked against its
//! digest, and only then started. PrusaLink requires HTTP digest
//! authentication: build the transport with
//! [`HttpTransport::with_digest`].

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::{Transport, TransportError, attempt_file, attempt_from_file};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub use terramold_driver_http::HttpTransport;

/// Settings of a PrusaLink driver.
#[derive(Debug, Clone, PartialEq)]
pub struct PrusaLinkConfig {
    /// The printer's safety limits. The driver checks every input against
    /// them again and refuses inputs when they are not set.
    pub fdm_limits: Option<FdmLimits>,
    /// The storage that holds attempt files, such as `usb`.
    pub storage: String,
}

impl Default for PrusaLinkConfig {
    fn default() -> Self {
        Self {
            fdm_limits: None,
            storage: "usb".into(),
        }
    }
}

/// A driver for one printer with PrusaLink.
#[derive(Debug)]
pub struct PrusaLinkDriver<T> {
    transport: T,
    config: PrusaLinkConfig,
    staged: HashMap<String, StagedInput>,
    started: HashSet<AttemptId>,
}

/// What PrusaLink reports about the printer and its job.
struct Status {
    printer: String,
    job: Option<Job>,
}

struct Job {
    id: u64,
    state: String,
    progress: f64,
    attempt: Option<AttemptId>,
}

impl Status {
    fn phase(&self) -> MachinePhase {
        match self.printer.as_str() {
            "IDLE" | "READY" | "FINISHED" | "STOPPED" => MachinePhase::Idle,
            "BUSY" | "PRINTING" => MachinePhase::Busy,
            "PAUSED" => MachinePhase::Paused,
            "ATTENTION" | "ERROR" => MachinePhase::Error,
            _ => MachinePhase::Unknown,
        }
    }
}

impl<T: Transport> PrusaLinkDriver<T> {
    /// Creates a driver over a transport.
    pub fn new(transport: T, config: PrusaLinkConfig) -> Self {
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

    fn file_path(&self, file: &str) -> String {
        format!("/api/v1/files/{}/{file}", self.config.storage)
    }

    fn json(&mut self, path: &str) -> Result<Option<Value>, TransportError> {
        let body = self.transport.get(path)?;
        if body.is_empty() {
            // 204 No Content.
            return Ok(None);
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|e| TransportError::NoAnswer(format!("invalid answer: {e}")))
    }

    fn status(&mut self) -> Result<Status, TransportError> {
        let status = self.json("/api/v1/status")?.unwrap_or_default();
        let printer = status["printer"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let job = match self.json("/api/v1/job")? {
            Some(job) if job["id"].is_u64() => Some(Job {
                id: job["id"].as_u64().unwrap_or_default(),
                state: job["state"].as_str().unwrap_or_default().to_owned(),
                progress: (job["progress"].as_f64().unwrap_or(0.0) / 100.0).clamp(0.0, 1.0),
                attempt: self.attempt_of(&job["file"]),
            }),
            _ => None,
        };
        Ok(Status { printer, job })
    }

    /// The attempt a job file belongs to. Printers report either the folder
    /// in `path` and the long name in `display_name`, or the whole path in
    /// short 8.3 names with `display_path` and `display_name` in long names.
    fn attempt_of(&self, file: &Value) -> Option<AttemptId> {
        let name = file["display_name"].as_str().or(file["name"].as_str())?;
        let storage = format!("/{}/", self.config.storage);
        [&file["display_path"], &file["path"]]
            .into_iter()
            .filter_map(Value::as_str)
            .find_map(|folder| {
                let folder = folder.strip_prefix(&storage).unwrap_or(folder);
                let path = format!("{}/{name}", folder.trim_matches('/'));
                attempt_from_file(&path)
            })
    }

    fn current(&mut self, attempt: &AttemptId) -> Result<u64, DriverError> {
        let status = self.status().map_err(unreachable)?;
        match status.job {
            Some(job)
                if job.attempt.as_ref() == Some(attempt)
                    && matches!(job.state.as_str(), "PRINTING" | "PAUSED") =>
            {
                Ok(job.id)
            }
            _ => Err(DriverError::Refused("NotCurrentAttempt".into())),
        }
    }

    /// Uploads the input as the attempt's file and checks what was stored.
    fn upload_attempt(&mut self, file: &str, input: &StagedInput) -> Result<(), &'static str> {
        let headers = [("Overwrite", "?0"), ("Print-After-Upload", "?0")];
        match self
            .transport
            .put(&self.file_path(file), &headers, &input.bytes)
        {
            Ok(_) => {}
            Err(TransportError::NotDelivered(_)) => return Err("Unreachable"),
            Err(_) => return Err("InputRejected"),
        }
        let info = self
            .json(&self.file_path(file))
            .ok()
            .flatten()
            .ok_or("InputRejected")?;
        let download = info["refs"]["download"].as_str().ok_or("InputRejected")?;
        let stored = self.transport.get(download).map_err(|_| "InputRejected")?;
        if !digest::matches(&stored, &input.digest) {
            return Err("InputRejected");
        }
        Ok(())
    }
}

impl<T: Transport> Driver for PrusaLinkDriver<T> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "prusalink".into(),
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
        let phase = status.phase();
        // A printer that wants a person, such as after a filament runout.
        let attention = status.printer == "ATTENTION";
        // Prints that Terramold did not start belong to someone else.
        let attempt = status.job.and_then(|job| {
            let state = match job.state.as_str() {
                "PRINTING" => AttemptState::Running,
                "PAUSED" => AttemptState::Paused,
                "FINISHED" => AttemptState::Succeeded,
                "STOPPED" => AttemptState::Cancelled,
                "ERROR" => AttemptState::Failed {
                    reason: "MachineError".into(),
                },
                _ => return None,
            };
            let progress = if state == AttemptState::Succeeded {
                1.0
            } else {
                job.progress
            };
            let pause_reason =
                (attention && state == AttemptState::Paused).then(|| "MachineAttention".into());
            Some(AttemptObservation {
                id: job.attempt?,
                state,
                progress,
                pause_reason,
            })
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
        // The file is transferred at the start, under the attempt's name.
        self.transport.get("/api/version").map_err(unreachable)?;
        self.staged.insert(input.name.clone(), input.clone());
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

        // Nothing that makes the printer move has been sent yet, so any
        // failure until the start request had no physical effect.
        let Ok(status) = self.status() else {
            return rejected("Unreachable");
        };
        if status.job.as_ref().and_then(|j| j.attempt.as_ref()) == Some(attempt) {
            // This attempt already began, perhaps before the agent restarted.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        match self.json(&self.file_path(&file)) {
            Err(TransportError::Status { code: 404, .. }) => {}
            // PrusaLink keeps no print history: a file left by an earlier
            // start of this attempt may or may not have been printed.
            Ok(_) => return StartOutcome::Indeterminate,
            Err(_) => return rejected("Unreachable"),
        }
        match status.phase() {
            MachinePhase::Idle => {}
            MachinePhase::Busy | MachinePhase::Paused => return rejected("MachineBusy"),
            _ => return rejected("MachineNotReady"),
        }
        let Some(staged) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        if let Err(reason) = self.upload_attempt(&file, &staged) {
            return rejected(reason);
        }

        // The only request that makes the printer move.
        match self.transport.post(&self.file_path(&file), &json!(null)) {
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
        let id = self.current(attempt)?;
        self.transport
            .put(&format!("/api/v1/job/{id}/pause"), &[], &[])
            .map(|_| ())
            .map_err(refused)
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        let id = self.current(attempt)?;
        self.transport
            .put(&format!("/api/v1/job/{id}/resume"), &[], &[])
            .map(|_| ())
            .map_err(refused)
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        let id = self.current(attempt)?;
        self.transport
            .delete(&format!("/api/v1/job/{id}"))
            .map(|_| ())
            .map_err(refused)
    }
}

fn unreachable(error: TransportError) -> DriverError {
    match error {
        TransportError::Status { code, message } if code < 500 => DriverError::Refused(message),
        _ => DriverError::Unreachable,
    }
}

fn refused(error: TransportError) -> DriverError {
    match error {
        TransportError::Status { message, .. } => DriverError::Refused(message),
        _ => DriverError::Unreachable,
    }
}
