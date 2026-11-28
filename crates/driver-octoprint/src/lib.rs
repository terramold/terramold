//! Terramold driver for printers behind an [OctoPrint](https://octoprint.org/)
//! host, through its REST API.
//!
//! OctoPrint streams G-code to the printer over a serial line. Each attempt
//! prints its own file, named after the attempt (see
//! [`terramold_driver_http::attempt_file`]), so the driver recognises an
//! attempt after a restart and never sends a second start for it. OctoPrint
//! cannot rename a file when it copies one, so the file is uploaded at the
//! start, read back and checked against its digest before it is selected.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::{
    ATTEMPTS_DIR, Transport, TransportError, attempt_file, attempt_from_file,
};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub use terramold_driver_http::HttpTransport;

/// Settings of an OctoPrint driver.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OctoPrintConfig {
    /// The printer's safety limits. The driver checks every input against
    /// them again and refuses inputs when they are not set.
    pub fdm_limits: Option<FdmLimits>,
}

/// A driver for one printer behind an OctoPrint host.
#[derive(Debug)]
pub struct OctoPrintDriver<T> {
    transport: T,
    config: OctoPrintConfig,
    staged: HashMap<String, StagedInput>,
    started: HashSet<AttemptId>,
    cancelled: HashSet<AttemptId>,
}

/// What OctoPrint reports about the printer and its job.
struct Status {
    operational: bool,
    printing: bool,
    paused: bool,
    error: bool,
    job: Option<String>,
    progress: f64,
}

impl Status {
    fn busy(&self) -> bool {
        self.printing || self.paused
    }
}

impl<T: Transport> OctoPrintDriver<T> {
    /// Creates a driver over a transport.
    pub fn new(transport: T, config: OctoPrintConfig) -> Self {
        Self {
            transport,
            config,
            staged: HashMap::new(),
            started: HashSet::new(),
            cancelled: HashSet::new(),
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

    fn json(&mut self, path: &str) -> Result<Value, TransportError> {
        let body = self.transport.get(path)?;
        serde_json::from_slice(&body)
            .map_err(|e| TransportError::NoAnswer(format!("invalid answer: {e}")))
    }

    /// Reads the printer flags and the current job. OctoPrint answers 409
    /// while it is not connected to the printer.
    fn status(&mut self) -> Result<Status, TransportError> {
        let printer = self.json("/api/printer?exclude=temperature,sd")?;
        let job = self.json("/api/job")?;
        let flags = &printer["state"]["flags"];
        let flag = |name: &str| flags[name].as_bool().unwrap_or(false);
        let file = &job["job"]["file"];
        let job_path = (file["origin"] == "local")
            .then(|| file["path"].as_str().map(str::to_owned))
            .flatten();
        Ok(Status {
            operational: flag("operational"),
            printing: flag("printing") || flag("cancelling"),
            paused: flag("paused") || flag("pausing"),
            error: flag("error") || flag("closedOrError"),
            job: job_path,
            progress: (job["progress"]["completion"].as_f64().unwrap_or(0.0) / 100.0)
                .clamp(0.0, 1.0),
        })
    }

    /// Whether the last print of a file succeeded, if it was ever printed.
    /// OctoPrint 1.x calls the history `prints`; 2.0 calls it `print`.
    fn last_print(&mut self, file: &str) -> Result<Option<bool>, TransportError> {
        let info = match self.json(&format!("/api/files/local/{file}")) {
            Ok(info) => info,
            Err(TransportError::Status { code: 404, .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let history = info.get("prints").or_else(|| info.get("print"));
        Ok(history.and_then(|h| h["last"]["success"].as_bool()))
    }

    fn control(&mut self, attempt: &AttemptId, command: Value) -> Result<(), DriverError> {
        let status = self.status().map_err(unreachable)?;
        let ours = status.job.as_deref().and_then(attempt_from_file).as_ref() == Some(attempt);
        if !ours || !status.busy() {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        self.transport
            .post("/api/job", &command)
            .map(|_| ())
            .map_err(|e| match e {
                TransportError::Status { message, .. } => DriverError::Refused(message),
                _ => DriverError::Unreachable,
            })
    }

    /// Uploads the input as the attempt's file and checks what was stored.
    fn upload_attempt(&mut self, file: &str, input: &StagedInput) -> Result<(), &'static str> {
        let name = file.trim_start_matches(ATTEMPTS_DIR);
        let folder = ATTEMPTS_DIR.trim_end_matches('/');
        let fields = [("path", folder), ("select", "false"), ("print", "false")];
        match self
            .transport
            .upload("/api/files/local", &fields, name, &input.bytes)
        {
            Ok(_) => {}
            Err(TransportError::NotDelivered(_)) => return Err("Unreachable"),
            Err(_) => return Err("InputRejected"),
        }
        let stored = self
            .transport
            .get(&format!("/downloads/files/local/{file}"))
            .map_err(|_| "InputRejected")?;
        if !digest::matches(&stored, &input.digest) {
            return Err("InputRejected");
        }
        Ok(())
    }
}

impl<T: Transport> Driver for OctoPrintDriver<T> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "octoprint".into(),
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
            execution: Execution::Streamed,
            start_confirmation: StartConfirmation::Confirmed,
            idempotent_start: true,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let status = self.status().map_err(unreachable)?;
        let phase = if status.error {
            MachinePhase::Error
        } else if status.paused {
            MachinePhase::Paused
        } else if status.printing {
            MachinePhase::Busy
        } else if status.operational {
            MachinePhase::Idle
        } else {
            MachinePhase::Unknown
        };

        // Prints that Terramold did not start belong to someone else.
        let Some((file, id)) = status
            .job
            .as_deref()
            .and_then(|f| attempt_from_file(f).map(|id| (f.to_owned(), id)))
        else {
            return Ok(Observation {
                phase,
                attempt: None,
            });
        };
        let state = if status.error {
            Some(AttemptState::Failed {
                reason: "MachineError".into(),
            })
        } else if status.paused {
            Some(AttemptState::Paused)
        } else if status.printing {
            Some(AttemptState::Running)
        } else {
            match self.last_print(&file).map_err(unreachable)? {
                Some(true) => Some(AttemptState::Succeeded),
                Some(false) if self.cancelled.contains(&id) => Some(AttemptState::Cancelled),
                Some(false) => Some(AttemptState::Failed {
                    reason: "PrintFailed".into(),
                }),
                // Selected but not yet begun.
                None => None,
            }
        };
        let progress = if state == Some(AttemptState::Succeeded) {
            1.0
        } else {
            status.progress
        };
        Ok(Observation {
            phase,
            attempt: state.map(|state| AttemptObservation {
                id,
                state,
                progress,
                pause_reason: None,
            }),
        })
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
        // failure until the select had no physical effect.
        let Ok(status) = self.status() else {
            return rejected("Unreachable");
        };
        let current = status.job.as_deref() == Some(file.as_str());
        let already_ran = match self.last_print(&file) {
            Ok(last) => last.is_some(),
            Err(_) => return rejected("Unreachable"),
        };
        if (current && status.busy()) || already_ran {
            // This attempt already began, perhaps before the agent restarted.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        if status.error || !status.operational {
            return rejected("MachineNotReady");
        }
        if status.busy() {
            return rejected("MachineBusy");
        }
        let Some(staged) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        if let Err(reason) = self.upload_attempt(&file, &staged) {
            return rejected(reason);
        }

        // The only request that makes the printer move.
        let select = json!({ "command": "select", "print": true });
        match self
            .transport
            .post(&format!("/api/files/local/{file}"), &select)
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
        self.control(attempt, json!({ "command": "pause", "action": "pause" }))
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, json!({ "command": "pause", "action": "resume" }))
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, json!({ "command": "cancel" }))?;
        self.cancelled.insert(attempt.clone());
        Ok(())
    }
}

fn unreachable(error: TransportError) -> DriverError {
    match error {
        // OctoPrint answers 409 while it is not connected to the printer.
        TransportError::Status { code: 409, .. } => DriverError::Unreachable,
        TransportError::Status { code, message } if code < 500 => DriverError::Refused(message),
        _ => DriverError::Unreachable,
    }
}
