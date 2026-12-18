//! Terramold driver for resin printers that speak SDCP, the Smart Device
//! Control Protocol of Elegoo's Saturn and Mars printers (version 3).
//!
//! The printer takes commands over a WebSocket on port 3030 and files over
//! HTTP on the same port, with no account. A resin printer has no motion
//! the agent could check: it projects layers its slicer already computed,
//! and its firmware refuses files made for another model or resolution.
//! The driver checks the file's digest, uploads it with the MD5 check on,
//! and leaves those checks to the printer.
//!
//! Each attempt uploads its own copy, named after the attempt (see
//! [`attempt_file`]), so the driver recognises its own print after a
//! restart and never starts an attempt twice.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::{decode_attempt, encode_attempt};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

#[cfg(feature = "network")]
pub mod network;

/// Prefix of every file the driver creates.
const PREFIX: &str = "tm-";

/// SDCP commands.
const START: u32 = 128;
const PAUSE: u32 = 129;
const STOP: u32 = 130;
const RESUME: u32 = 131;

/// Why the printer could not be reached or did not take a request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// Nothing is known about the printer.
    #[error("the printer cannot be reached: {0}")]
    Unreachable(String),
    /// The request certainly did not reach the printer.
    #[error("the request was not delivered: {0}")]
    NotDelivered(String),
    /// The request may or may not have reached the printer.
    #[error("the connection was lost: {0}")]
    Lost(String),
}

/// The printer's WebSocket and file server.
pub trait Link {
    /// The latest status message.
    fn status(&mut self) -> Result<Value, LinkError>;
    /// Sends command `cmd` with `data` and returns the printer's answer,
    /// such as `{"Ack": 0}`.
    fn command(&mut self, cmd: u32, data: Value) -> Result<Value, LinkError>;
    /// Stores a file on the printer.
    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError>;
}

/// Settings of one printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdcpConfig {
    /// The extension of the files it prints, such as `goo` or `ctb`.
    pub extension: String,
}

impl Default for SdcpConfig {
    fn default() -> Self {
        Self {
            extension: "goo".into(),
        }
    }
}

/// The file an attempt prints.
pub fn attempt_file(attempt: &AttemptId, extension: &str) -> String {
    format!("{PREFIX}{}.{extension}", encode_attempt(attempt))
}

/// The attempt a file named by [`attempt_file`] belongs to, if any.
pub fn attempt_from_file(file: &str) -> Option<AttemptId> {
    let name = file.rsplit('/').next()?.strip_prefix(PREFIX)?;
    decode_attempt(name.rsplit_once('.')?.0)
}

/// Why the printer refused to start, by its `Ack` code.
fn refusal(ack: u64) -> String {
    match ack {
        1 => "MachineBusy",
        2 => "FileNotFound",
        3 => "Md5Failed",
        4 => "FileReadFailed",
        5 => "ResolutionMismatch",
        6 => "UnknownFormat",
        7 => "MachineModelMismatch",
        _ => "Refused",
    }
    .to_owned()
}

/// Why a print failed, by its `ErrorNumber`.
fn failure(error: u64) -> String {
    match error {
        1 => "Md5Failed",
        2 => "FileReadFailed",
        3 => "ResolutionMismatch",
        4 => "UnknownFormat",
        5 => "MachineModelMismatch",
        _ => "MachineError",
    }
    .to_owned()
}

struct Status {
    current: Vec<u64>,
    print: u64,
    file: String,
    progress: f64,
    error: u64,
}

impl Status {
    fn printing(&self) -> bool {
        self.current.contains(&1)
    }

    fn busy(&self) -> bool {
        self.current.iter().any(|s| *s != 0)
    }
}

fn status_of(message: &Value) -> Status {
    let status = &message["Status"];
    let info = &status["PrintInfo"];
    let number = |v: &Value| v.as_u64().unwrap_or(0);
    let current = match &status["CurrentStatus"] {
        Value::Array(values) => values.iter().map(number).collect(),
        other => vec![number(other)],
    };
    let total = number(&info["TotalLayer"]);
    #[allow(clippy::cast_precision_loss)]
    let progress = if total == 0 {
        0.0
    } else {
        (number(&info["CurrentLayer"]) as f64 / total as f64).clamp(0.0, 1.0)
    };
    Status {
        current,
        print: number(&info["Status"]),
        file: info["Filename"].as_str().unwrap_or_default().to_owned(),
        progress,
        error: number(&info["ErrorNumber"]),
    }
}

fn unreachable(_: LinkError) -> DriverError {
    DriverError::Unreachable
}

/// A resin printer that speaks SDCP.
#[derive(Debug)]
pub struct SdcpDriver<L> {
    link: L,
    config: SdcpConfig,
    staged: HashMap<String, Vec<u8>>,
    started: HashSet<AttemptId>,
}

impl<L: Link> SdcpDriver<L> {
    /// A driver talking to the printer through `link`.
    pub fn new(link: L, config: SdcpConfig) -> Self {
        Self {
            link,
            config,
            staged: HashMap::new(),
            started: HashSet::new(),
        }
    }

    /// The link to the printer.
    pub fn link(&self) -> &L {
        &self.link
    }

    /// The link to the printer, to change it.
    pub fn link_mut(&mut self) -> &mut L {
        &mut self.link
    }

    fn status(&mut self) -> Result<Status, LinkError> {
        self.link.status().map(|s| status_of(&s))
    }

    fn control(&mut self, attempt: &AttemptId, cmd: u32) -> Result<(), DriverError> {
        let status = self.status().map_err(unreachable)?;
        if attempt_from_file(&status.file).as_ref() != Some(attempt) || !status.printing() {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        let answer = self.link.command(cmd, json!({})).map_err(|e| match e {
            LinkError::NotDelivered(_) | LinkError::Unreachable(_) => DriverError::Unreachable,
            LinkError::Lost(message) => DriverError::Refused(message),
        })?;
        match answer["Ack"].as_u64().unwrap_or(0) {
            0 => Ok(()),
            ack => Err(DriverError::Refused(refusal(ack))),
        }
    }
}

impl<L: Link> Driver for SdcpDriver<L> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "elegoo-sdcp".into(),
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
        let paused = matches!(status.print, 5 | 6);
        let phase = if status.printing() && paused {
            MachinePhase::Paused
        } else if status.busy() {
            MachinePhase::Busy
        } else {
            MachinePhase::Idle
        };
        let state = match status.print {
            _ if status.error != 0 => Some(AttemptState::Failed {
                reason: failure(status.error),
            }),
            5 | 6 => Some(AttemptState::Paused),
            7 | 8 => Some(AttemptState::Cancelled),
            9 => Some(AttemptState::Succeeded),
            _ if status.printing() => Some(AttemptState::Running),
            _ => None,
        };
        // Prints that Terramold did not start belong to someone else.
        let attempt = attempt_from_file(&status.file)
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
        self.staged.insert(input.name.clone(), input.bytes.clone());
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
        let file = attempt_file(attempt, &self.config.extension);

        // Nothing has been sent yet, so any failure here had no effect.
        let Ok(status) = self.status() else {
            return rejected("Unreachable");
        };
        if status.file == file && status.printing() {
            // This attempt already began, perhaps before the agent restarted.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        if status.busy() {
            return rejected("MachineBusy");
        }
        let Some(bytes) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        if self.link.upload(&file, &bytes).is_err() {
            return rejected("InputRejected");
        }

        // The only request that makes the printer move.
        match self
            .link
            .command(START, json!({ "Filename": file, "StartLayer": 0 }))
        {
            Ok(answer) => match answer["Ack"].as_u64().unwrap_or(0) {
                0 => {
                    self.started.insert(attempt.clone());
                    StartOutcome::Accepted
                }
                ack => rejected(&refusal(ack)),
            },
            Err(LinkError::NotDelivered(_) | LinkError::Unreachable(_)) => rejected("Unreachable"),
            Err(LinkError::Lost(_)) => StartOutcome::Indeterminate,
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, PAUSE)
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, RESUME)
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, STOP)
    }
}
