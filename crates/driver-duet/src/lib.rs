//! Terramold driver for machines that run
//! [RepRapFirmware](https://docs.duet3d.com/), such as Duet boards, over
//! its HTTP interface (`rr_` requests).
//!
//! The same requests work on a Duet in standalone mode and, through
//! DuetWebServer's compatibility layer, on a Duet with a single-board
//! computer. Each attempt prints its own copy of the input from the SD
//! card, named after the attempt (see [`attempt_path`]), so the driver
//! recognises its own print after a restart and never starts an attempt
//! twice.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub use terramold_driver_http::{HttpTransport, Transport, TransportError};
use terramold_driver_http::{attempt_file, attempt_from_file};

/// The folder on the SD card that holds G-code files.
const GCODES: &str = "0:/gcodes/";

/// Settings of a RepRapFirmware driver.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DuetConfig {
    /// The printer's safety limits. The driver checks every input against
    /// them again and refuses inputs when they are not set.
    pub fdm_limits: Option<FdmLimits>,
    /// The board's password, set with `M551`, if it has one.
    pub password: Option<String>,
}

/// A driver for one machine running RepRapFirmware.
#[derive(Debug)]
pub struct DuetDriver<T> {
    transport: T,
    config: DuetConfig,
    staged: HashMap<String, StagedInput>,
    started: HashSet<AttemptId>,
}

/// The path on the board of the file an attempt prints.
pub fn attempt_path(attempt: &AttemptId) -> String {
    format!("{GCODES}{}", attempt_file(attempt))
}

/// The attempt a path on the board belongs to, if any.
fn attempt_of(path: &str) -> Option<AttemptId> {
    attempt_from_file(path.strip_prefix(GCODES)?)
}

/// What the board reports.
struct Status {
    status: String,
    file: Option<String>,
    size: u64,
    position: u64,
    last_file: Option<String>,
    last_cancelled: bool,
    last_aborted: bool,
}

impl Status {
    fn phase(&self) -> MachinePhase {
        match self.status.as_str() {
            "idle" => MachinePhase::Idle,
            "processing" | "simulating" | "busy" | "changingTool" | "resuming" | "pausing"
            | "cancelling" | "starting" => MachinePhase::Busy,
            "paused" | "held" => MachinePhase::Paused,
            "halted" | "off" => MachinePhase::Error,
            "updating" => MachinePhase::Maintenance,
            _ => MachinePhase::Unknown,
        }
    }

    fn printing(&self) -> bool {
        self.file.is_some()
            && matches!(
                self.status.as_str(),
                "processing" | "pausing" | "paused" | "resuming" | "cancelling" | "held"
            )
    }
}

impl<T: Transport> DuetDriver<T> {
    /// Creates a driver over a transport.
    pub fn new(transport: T, config: DuetConfig) -> Self {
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

    /// Opens a session on the board.
    fn connect(&mut self) -> Result<(), DriverError> {
        let password = self.config.password.clone().unwrap_or_default();
        let path = format!("/rr_connect?password={}", encode(&password));
        let body = self.transport.get(&path).map_err(unreachable)?;
        let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
        match answer["err"].as_i64() {
            Some(0) => Ok(()),
            Some(2) => Err(DriverError::Refused("NoSessionsLeft".into())),
            _ => Err(DriverError::Refused("WrongPassword".into())),
        }
    }

    /// A GET that opens a session first when the board asks for one.
    fn get(&mut self, path: &str) -> Result<Vec<u8>, DriverError> {
        match self.transport.get(path) {
            Err(TransportError::Status { code: 401, .. }) => {
                self.connect()?;
                self.transport.get(path).map_err(unreachable)
            }
            other => other.map_err(unreachable),
        }
    }

    fn model(&mut self, key: &str) -> Result<Value, DriverError> {
        let body = self.get(&format!("/rr_model?key={key}&flags=d99v"))?;
        let value: Value = serde_json::from_slice(&body)
            .map_err(|_| DriverError::Refused("InvalidAnswer".into()))?;
        Ok(value["result"].clone())
    }

    fn status(&mut self) -> Result<Status, DriverError> {
        let state = self.model("state")?;
        let job = self.model("job")?;
        let text = |v: &Value| v.as_str().map(str::to_owned);
        Ok(Status {
            status: text(&state["status"]).unwrap_or_default(),
            file: text(&job["file"]["fileName"]),
            size: job["file"]["size"].as_u64().unwrap_or(0),
            position: job["filePosition"].as_u64().unwrap_or(0),
            last_file: text(&job["lastFileName"]),
            last_cancelled: job["lastFileCancelled"].as_bool().unwrap_or(false),
            last_aborted: job["lastFileAborted"].as_bool().unwrap_or(false),
        })
    }

    fn gcode(&mut self, code: &str) -> Result<(), DriverError> {
        self.get(&format!("/rr_gcode?gcode={}", encode(code)))
            .map(|_| ())
    }

    fn control(&mut self, attempt: &AttemptId, codes: &[&str]) -> Result<(), DriverError> {
        let status = self.status()?;
        let ours = status.file.as_deref().and_then(attempt_of).as_ref() == Some(attempt);
        if !ours || !status.printing() {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        for code in codes {
            self.gcode(code)?;
        }
        Ok(())
    }

    /// Uploads the input as the attempt's file and checks what was stored.
    fn upload_attempt(&mut self, path: &str, input: &StagedInput) -> Result<(), &'static str> {
        let query = format!(
            "/rr_upload?name={}&crc32={:08x}",
            encode(path),
            crc32(&input.bytes)
        );
        let send = |t: &mut T| t.post_bytes(&query, &[], &input.bytes);
        let answer = match send(&mut self.transport) {
            Err(TransportError::Status { code: 401, .. }) => {
                self.connect().map_err(|_| "Unreachable")?;
                send(&mut self.transport)
            }
            other => other,
        };
        let body = match answer {
            Ok(body) => body,
            Err(TransportError::NotDelivered(_)) => return Err("Unreachable"),
            Err(_) => return Err("InputRejected"),
        };
        let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
        if answer["err"].as_i64() != Some(0) {
            return Err("InputRejected");
        }
        let stored = self
            .get(&format!("/rr_download?name={}", encode(path)))
            .map_err(|_| "InputRejected")?;
        if !digest::matches(&stored, &input.digest) {
            return Err("InputRejected");
        }
        Ok(())
    }
}

impl<T: Transport> Driver for DuetDriver<T> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "duet".into(),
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
        let attempt = if let Some(id) = status.file.as_deref().and_then(attempt_of) {
            let state = match status.status.as_str() {
                "paused" | "pausing" | "held" => AttemptState::Paused,
                _ => AttemptState::Running,
            };
            let progress = if status.size > 0 {
                (status.position as f64 / status.size as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            Some(AttemptObservation {
                id,
                state,
                progress,
                pause_reason: None,
            })
        } else if let Some(id) = status.last_file.as_deref().and_then(attempt_of) {
            let state = if status.last_cancelled {
                AttemptState::Cancelled
            } else if status.last_aborted {
                AttemptState::Failed {
                    reason: "PrintAborted".into(),
                }
            } else {
                AttemptState::Succeeded
            };
            let progress = if state == AttemptState::Succeeded {
                1.0
            } else {
                0.0
            };
            Some(AttemptObservation {
                id,
                state,
                progress,
                pause_reason: None,
            })
        } else {
            None
        };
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
        let path = attempt_path(attempt);

        // Nothing that makes the machine move has been sent yet.
        let Ok(status) = self.status() else {
            return rejected("Unreachable");
        };
        let current = status.file.as_deref() == Some(path.as_str())
            || status.last_file.as_deref() == Some(path.as_str());
        if current {
            // This attempt already began, perhaps before the agent restarted.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        if status.printing() || status.phase() == MachinePhase::Busy {
            return rejected("MachineBusy");
        }
        if status.phase() != MachinePhase::Idle {
            return rejected("MachineNotReady");
        }
        let Some(staged) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        if let Err(reason) = self.upload_attempt(&path, &staged) {
            return rejected(reason);
        }

        // The only request that makes the machine move.
        let code = format!("M32 \"{path}\"");
        match self
            .transport
            .get(&format!("/rr_gcode?gcode={}", encode(&code)))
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
                self.started.insert(attempt.clone());
                StartOutcome::Indeterminate
            }
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, &["M25"])
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, &["M24"])
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        // RepRapFirmware cancels a print with M0 once it is paused.
        self.control(attempt, &["M25", "M0"])
    }
}

fn unreachable(error: TransportError) -> DriverError {
    match error {
        TransportError::Status { code, message } if code < 500 && code != 401 => {
            DriverError::Refused(message)
        }
        TransportError::Status { code: 401, .. } => DriverError::Refused("WrongPassword".into()),
        _ => DriverError::Unreachable,
    }
}

/// Percent-encodes a query value.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The CRC-32 (IEEE) of `bytes`, as `rr_upload` checks it.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
