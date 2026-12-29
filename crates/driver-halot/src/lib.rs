//! Terramold driver for Creality HALOT resin printers on the local network.
//!
//! The printer serves a WebSocket on port 18188. Commands that change or
//! read the print carry a token made from the network password shown on
//! its screen; files travel on the same socket in binary parts. The
//! protocol is not published by Creality: this driver follows what the
//! printer answers, as the MIT-licensed ResinDeck project documented it.
//!
//! A resin printer has no motion the agent could check: it projects layers
//! its slicer already computed, and checks the file it receives. Each
//! attempt uploads its own copy, named after the attempt (see
//! [`attempt_file`]), so the driver recognises its own print after a
//! restart and never starts an attempt twice.

use std::collections::{HashMap, HashSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use des::Des;
use des::cipher::{BlockEncrypt, KeyInit};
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
/// The key the printer's firmware encrypts passwords with.
const PASSWORD_KEY: [u8; 8] = *b"a85e9d68";
/// The second block some firmware expects after passwords longer than
/// four characters.
const SECOND_BLOCK: [u8; 8] = [0xAC, 0x47, 0xB0, 0x02, 0x88, 0x15, 0x6E, 0x5C];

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

/// The printer's WebSocket.
pub trait Link {
    /// The printer's answer to `GET_PRINT_STATUS`.
    fn status(&mut self) -> Result<Value, LinkError>;
    /// Sends a print command, which the link signs with the token, and
    /// returns the printer's answer.
    fn command(&mut self, command: Value) -> Result<Value, LinkError>;
    /// Sends a file the printer keeps.
    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError>;
}

/// The password does not fit the printer's rules.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the printer's password has 1 to 8 ASCII characters")]
pub struct PasswordError;

/// The token for the network `password` shown on the printer's screen.
/// Some firmware wants a second block after passwords longer than four
/// characters (`second_block`); the link tries both forms.
pub fn token(password: &str, second_block: bool) -> Result<String, PasswordError> {
    let bytes = password.as_bytes();
    if bytes.is_empty() || bytes.len() > 8 || !password.is_ascii() {
        return Err(PasswordError);
    }
    // PKCS#7 padding; only the first block is sent.
    #[allow(clippy::cast_possible_truncation)]
    let pad = (8 - bytes.len() % 8) as u8;
    let mut block = [pad; 8];
    block[..bytes.len()].copy_from_slice(bytes);
    let cipher = Des::new(&PASSWORD_KEY.into());
    let mut encrypted = block.into();
    cipher.encrypt_block(&mut encrypted);
    let mut out = encrypted.to_vec();
    if second_block && bytes.len() > 4 {
        out.extend_from_slice(&SECOND_BLOCK);
    }
    Ok(STANDARD.encode(out))
}

/// The key that names an upload: the file's last four bytes, which the
/// slicer writes as its checksum, as the printer prints them.
pub fn upload_key(bytes: &[u8]) -> String {
    let Some(tail) = bytes.last_chunk::<4>() else {
        return "0".into();
    };
    let value = i64::from(i32::from_le_bytes(*tail));
    if value < 0 {
        format!("-{:x}", -value)
    } else {
        format!("{value:x}")
    }
}

/// Settings of one printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HalotConfig {
    /// The extension of the files it prints, such as `cxdlpv4`.
    pub extension: String,
}

impl Default for HalotConfig {
    fn default() -> Self {
        Self {
            extension: "cxdlpv4".into(),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Printing,
    Pausing,
    Paused,
    Stopping,
    Stopped,
    Finishing,
    Finished,
    Failed,
    Unknown,
}

fn state_of(code: &str) -> State {
    match code {
        "" | "PRINT_GENERAL" => State::Idle,
        "PRINT_PROCESSING" | "PRINT_PROGRESS" | "PRINT_PRINTING" => State::Printing,
        "PRINT_PAUSING" => State::Pausing,
        "PRINT_PAUSE" => State::Paused,
        // The firmware spells it both ways.
        "PRINT_STOPING" | "PRINT_STOPPING" => State::Stopping,
        "PRINT_STOP" => State::Stopped,
        "PRINT_COMPLETING" => State::Finishing,
        "PRINT_COMPLETE" | "PRINT_END" => State::Finished,
        "PRINT_FAIL" => State::Failed,
        _ => State::Unknown,
    }
}

struct Status {
    state: State,
    file: String,
    progress: f64,
}

impl Status {
    fn busy(&self) -> bool {
        matches!(
            self.state,
            State::Printing | State::Pausing | State::Paused | State::Stopping | State::Finishing
        )
    }
}

fn number(value: &Value) -> f64 {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0.0)
}

fn status_of(reply: &Value) -> Status {
    let total = number(&reply["sliceLayerCount"]);
    let progress = if total > 0.0 {
        (number(&reply["curSliceLayer"]) / total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Status {
        state: state_of(reply["printStatus"].as_str().unwrap_or_default()),
        file: reply["filename"].as_str().unwrap_or_default().to_owned(),
        progress,
    }
}

fn unreachable(_: LinkError) -> DriverError {
    DriverError::Unreachable
}

/// A Creality HALOT resin printer.
#[derive(Debug)]
pub struct HalotDriver<L> {
    link: L,
    config: HalotConfig,
    staged: HashMap<String, Vec<u8>>,
    started: HashSet<AttemptId>,
}

impl<L: Link> HalotDriver<L> {
    /// A driver talking to the printer through `link`.
    pub fn new(link: L, config: HalotConfig) -> Self {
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

    /// Sends `cmd` if the printer runs `attempt` in one of `states`. The
    /// printer's pause command toggles, so the state decides.
    fn control(
        &mut self,
        attempt: &AttemptId,
        cmd: &str,
        states: &[State],
    ) -> Result<(), DriverError> {
        let status = self.status().map_err(unreachable)?;
        if attempt_from_file(&status.file).as_ref() != Some(attempt)
            || !states.contains(&status.state)
        {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        self.link
            .command(json!({ "cmd": cmd }))
            .map(drop)
            .map_err(|e| match e {
                LinkError::NotDelivered(_) | LinkError::Unreachable(_) => DriverError::Unreachable,
                LinkError::Lost(message) => DriverError::Refused(message),
            })
    }
}

impl<L: Link> Driver for HalotDriver<L> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "creality-halot".into(),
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
            start_confirmation: StartConfirmation::Unconfirmed,
            idempotent_start: true,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let status = self.status().map_err(unreachable)?;
        let phase = match status.state {
            State::Pausing | State::Paused => MachinePhase::Paused,
            _ if status.busy() => MachinePhase::Busy,
            State::Unknown => MachinePhase::Unknown,
            _ => MachinePhase::Idle,
        };
        let state = match status.state {
            State::Printing | State::Finishing => Some(AttemptState::Running),
            State::Pausing | State::Paused => Some(AttemptState::Paused),
            State::Stopping | State::Stopped => Some(AttemptState::Cancelled),
            State::Finished => Some(AttemptState::Succeeded),
            State::Failed => Some(AttemptState::Failed {
                reason: "MachineError".into(),
            }),
            State::Idle | State::Unknown => None,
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
        if status.file == file && status.busy() {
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
            .command(json!({ "cmd": "START_PRINT", "filename": file }))
        {
            Ok(_) => {
                self.started.insert(attempt.clone());
                StartOutcome::Accepted
            }
            Err(LinkError::NotDelivered(_) | LinkError::Unreachable(_)) => rejected("Unreachable"),
            Err(LinkError::Lost(_)) => StartOutcome::Indeterminate,
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "PRINT_PAUSE", &[State::Printing])
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "PRINT_PAUSE", &[State::Paused])
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(
            attempt,
            "PRINT_STOP",
            &[State::Printing, State::Pausing, State::Paused],
        )
    }
}
