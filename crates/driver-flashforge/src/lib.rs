//! Terramold drivers for FlashForge printers on the local network.
//!
//! [`FlashForgeDriver`] uses the LAN-mode HTTP API on port 8898 of the
//! Adventurer 5M, 5M Pro, AD5X and Creator 5 series. It needs the printer's
//! serial number and the check code shown on its screen, and no cloud
//! account. Each attempt uploads its own file, named after the attempt (see
//! [`attempt_file`]), so the driver recognises its print after a restart
//! and never starts an attempt twice.
//!
//! [`legacy::LegacyDriver`] observes older models (Adventurer 3 and 4,
//! Finder, Guider, Dreamer) over their TCP interface on port 8899.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::{decode_attempt, encode_attempt};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub use terramold_driver_http::{HttpTransport, Transport, TransportError};

pub mod legacy;

/// The port of the LAN-mode HTTP API.
pub const HTTP_PORT: u16 = 8898;

/// The prefix of every file the driver creates.
const PREFIX: &str = "tm-";

/// Why an older printer could not be reached.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// The request certainly did not reach the printer.
    #[error("the request was not delivered: {0}")]
    NotDelivered(String),
    /// The request may or may not have reached the printer.
    #[error("the connection was lost: {0}")]
    Lost(String),
}

/// Settings of one printer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlashForgeConfig {
    /// Its serial number, as on its screen.
    pub serial: String,
    /// The check code shown on its screen in LAN mode.
    pub check_code: String,
    /// The printer's safety limits. The driver checks every G-code input
    /// against them again and refuses inputs when they are not set.
    pub fdm_limits: Option<FdmLimits>,
    /// Whether the printer levels its bed before each print.
    pub level_before_print: bool,
}

/// The file an attempt prints.
pub fn attempt_file(attempt: &AttemptId) -> String {
    format!("{PREFIX}{}.gcode", encode_attempt(attempt))
}

fn attempt_of(file: &str) -> Option<AttemptId> {
    let name = file.rsplit('/').next()?;
    decode_attempt(name.strip_prefix(PREFIX)?.strip_suffix(".gcode")?)
}

/// What the printer reports.
struct Status {
    status: String,
    file: String,
    progress: f64,
}

impl Status {
    fn phase(&self) -> MachinePhase {
        match self.status.as_str() {
            "ready" | "completed" | "cancel" => MachinePhase::Idle,
            "pausing" | "pause" => MachinePhase::Paused,
            "error" => MachinePhase::Error,
            // FlashForge's own advice: an unknown value means busy.
            _ => MachinePhase::Busy,
        }
    }

    fn attempt_state(&self) -> Option<AttemptState> {
        match self.status.as_str() {
            "printing" | "heating" | "busy" | "calibrate_doing" | "downloading" | "sending"
            | "unzipping" | "canceling" => Some(AttemptState::Running),
            "pausing" | "pause" => Some(AttemptState::Paused),
            "cancel" => Some(AttemptState::Cancelled),
            "completed" => Some(AttemptState::Succeeded),
            "error" => Some(AttemptState::Failed {
                reason: "MachineError".into(),
            }),
            _ => None,
        }
    }
}

/// A driver for one printer with the LAN-mode HTTP API.
#[derive(Debug)]
pub struct FlashForgeDriver<T> {
    transport: T,
    config: FlashForgeConfig,
    staged: HashMap<String, StagedInput>,
    started: HashSet<AttemptId>,
}

impl<T: Transport> FlashForgeDriver<T> {
    /// Creates a driver over a transport to `http://<printer>:8898`.
    pub fn new(transport: T, config: FlashForgeConfig) -> Self {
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

    fn call(&mut self, path: &str, extra: Value) -> Result<Value, CallError> {
        let mut body = json!({
            "serialNumber": self.config.serial,
            "checkCode": self.config.check_code,
        });
        if let (Some(map), Value::Object(extra)) = (body.as_object_mut(), extra) {
            map.extend(extra);
        }
        let answer = self
            .transport
            .post(path, &body)
            .map_err(CallError::Transport)?;
        let value: Value = serde_json::from_slice(&answer)
            .map_err(|e| CallError::Transport(TransportError::NoAnswer(e.to_string())))?;
        match value["code"].as_i64() {
            Some(0) => Ok(value),
            Some(code) => Err(CallError::Code(code)),
            None => Err(CallError::Transport(TransportError::NoAnswer(
                "no code in the answer".into(),
            ))),
        }
    }

    fn status(&mut self) -> Result<Status, DriverError> {
        let value = self.call("/detail", json!({})).map_err(driver_error)?;
        let detail = &value["detail"];
        Ok(Status {
            status: detail["status"].as_str().unwrap_or_default().to_owned(),
            file: detail["printFileName"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            progress: detail["printProgress"]
                .as_f64()
                .unwrap_or(0.0)
                .clamp(0.0, 1.0),
        })
    }

    fn control(&mut self, attempt: &AttemptId, action: &str) -> Result<(), DriverError> {
        let status = self.status()?;
        let active = matches!(
            status.attempt_state(),
            Some(AttemptState::Running | AttemptState::Paused)
        );
        if attempt_of(&status.file).as_ref() != Some(attempt) || !active {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        let payload = json!({ "payload": {
            "cmd": "jobCtl_cmd",
            "args": { "jobID": "", "action": action },
        }});
        self.call("/control", payload)
            .map(|_| ())
            .map_err(driver_error)
    }

    fn upload(&mut self, file: &str, bytes: &[u8]) -> Result<(), &'static str> {
        let mut boundary = String::from("terramold-boundary");
        while bytes
            .windows(boundary.len())
            .any(|w| w == boundary.as_bytes())
        {
            boundary.push('x');
        }
        let mut form = Vec::with_capacity(bytes.len() + 256);
        form.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"gcodeFile\"; filename=\"{file}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        form.extend_from_slice(bytes);
        form.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let size = bytes.len().to_string();
        let level = if self.config.level_before_print {
            "true"
        } else {
            "false"
        };
        let headers = [
            ("Content-Type", content_type.as_str()),
            ("serialNumber", self.config.serial.as_str()),
            ("checkCode", self.config.check_code.as_str()),
            ("fileSize", size.as_str()),
            ("printNow", "false"),
            ("levelingBeforePrint", level),
        ];
        let answer = match self.transport.post_bytes("/uploadGcode", &headers, &form) {
            Ok(answer) => answer,
            Err(TransportError::NotDelivered(_)) => return Err("Unreachable"),
            Err(_) => return Err("InputRejected"),
        };
        let value: Value = serde_json::from_slice(&answer).unwrap_or_default();
        if value["code"].as_i64() != Some(0) {
            return Err("InputRejected");
        }
        // The API cannot read a file back, so at least check it is listed.
        let listed = self
            .call("/gcodeList", json!({}))
            .map_err(|_| "InputRejected")?;
        let names = listed["gcodeList"]
            .as_array()
            .into_iter()
            .chain(listed["gcodeListDetail"].as_array())
            .flatten()
            .filter_map(|v| v.as_str().or_else(|| v["gcodeFileName"].as_str()));
        if !names.into_iter().any(|n| n == file) {
            return Err("InputRejected");
        }
        Ok(())
    }
}

enum CallError {
    Transport(TransportError),
    Code(i64),
}

fn driver_error(error: CallError) -> DriverError {
    match error {
        CallError::Code(1) => DriverError::Refused("WrongCheckCode".into()),
        CallError::Code(2) => DriverError::Refused("MachineBusy".into()),
        CallError::Code(code) => DriverError::Refused(format!("Code{code}")),
        CallError::Transport(TransportError::Status { code, message }) if code < 500 => {
            DriverError::Refused(message)
        }
        CallError::Transport(_) => DriverError::Unreachable,
    }
}

impl<T: Transport> Driver for FlashForgeDriver<T> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "flashforge".into(),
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
        let status = self.status()?;
        let phase = status.phase();
        let attempt = attempt_of(&status.file).and_then(|id| {
            let state = status.attempt_state()?;
            let progress = if state == AttemptState::Succeeded {
                1.0
            } else {
                status.progress
            };
            Some(AttemptObservation {
                id,
                state,
                progress,
                pause_reason: None,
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
        let status = match self.status() {
            Ok(status) => status,
            Err(DriverError::Unreachable) => return rejected("Unreachable"),
            Err(_) => return rejected("MachineRefused"),
        };
        if status.file == file && status.attempt_state().is_some() {
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        match status.phase() {
            MachinePhase::Idle => {}
            MachinePhase::Busy | MachinePhase::Paused => return rejected("MachineBusy"),
            _ => return rejected("MachineNotReady"),
        }
        let Some(staged) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        if let Err(reason) = self.upload(&file, &staged.bytes) {
            return rejected(reason);
        }
        // The only request that makes the printer move.
        let body = json!({
            "fileName": file,
            "levelingBeforePrint": self.config.level_before_print,
        });
        match self.call("/printGcode", body) {
            Ok(_) => {
                self.started.insert(attempt.clone());
                StartOutcome::Accepted
            }
            Err(CallError::Code(2)) => rejected("MachineBusy"),
            Err(CallError::Code(_)) => rejected("MachineRefused"),
            Err(CallError::Transport(TransportError::NotDelivered(_))) => rejected("Unreachable"),
            Err(CallError::Transport(TransportError::Status { .. })) => rejected("MachineRefused"),
            Err(CallError::Transport(TransportError::NoAnswer(_))) => {
                self.started.insert(attempt.clone());
                StartOutcome::Indeterminate
            }
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "pause")
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "continue")
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "cancel")
    }
}
