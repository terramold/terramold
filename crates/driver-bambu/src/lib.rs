//! Terramold driver for Bambu Lab printers on the local network.
//!
//! The printer must be in LAN mode with Developer Mode on: it then takes
//! commands over MQTT and files over FTPS, both authenticated with the
//! access code shown on its screen. Nothing goes through Bambu's cloud.
//!
//! The printer prints `.gcode.3mf` projects, as Bambu Studio and OrcaSlicer
//! export them. Each attempt uploads its own copy, named after the attempt
//! (see [`attempt_name`]), and the print's `subtask_name` carries the same
//! name. The driver can therefore tell which attempt the printer is
//! running, even after the agent restarts, and never sends a second start
//! for the same attempt.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

use md5::{Digest, Md5};
use serde_json::{Value, json};
use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::{decode_attempt, encode_attempt};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub mod connect;
#[cfg(feature = "network")]
pub mod network;

/// Prefix of every file and print name the driver creates.
const PREFIX: &str = "tm-";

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

/// The printer's two channels: MQTT for reports and commands, FTPS for
/// files.
pub trait Link {
    /// The printer's latest full report.
    fn report(&mut self) -> Result<Value, LinkError>;
    /// Publishes a command on the printer's request topic.
    fn request(&mut self, payload: &Value) -> Result<(), LinkError>;
    /// Stores a file at the root of the printer's storage.
    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError>;
}

/// Settings of one printer.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BambuConfig {
    /// Limits every project is checked against.
    pub fdm_limits: Option<FdmLimits>,
    /// Whether prints take filament from the AMS.
    pub use_ams: bool,
}

/// The name of the project and print for an attempt.
pub fn attempt_name(attempt: &AttemptId) -> String {
    format!("{PREFIX}{}", encode_attempt(attempt))
}

/// The attempt a print name made by [`attempt_name`] belongs to, if any.
pub fn attempt_from_name(name: &str) -> Option<AttemptId> {
    decode_attempt(name.strip_prefix(PREFIX)?)
}

/// A staged project, checked and ready to upload.
#[derive(Debug, Clone)]
struct Project {
    bytes: Vec<u8>,
    plate: String,
}

/// A Bambu Lab printer.
#[derive(Debug)]
pub struct BambuDriver<L> {
    link: L,
    config: BambuConfig,
    staged: HashMap<String, Project>,
    started: HashSet<AttemptId>,
    sequence: u64,
}

struct Status {
    state: String,
    name: String,
    progress: f64,
    error: u64,
}

fn status_of(report: &Value) -> Status {
    let print = &report["print"];
    let error = print["print_error"]
        .as_u64()
        .or_else(|| print["print_error"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0);
    let percent = print["mc_percent"]
        .as_f64()
        .or_else(|| print["mc_percent"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0.0);
    Status {
        state: print["gcode_state"].as_str().unwrap_or_default().to_owned(),
        name: print["subtask_name"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        progress: (percent / 100.0).clamp(0.0, 1.0),
        error,
    }
}

/// The printer's error code as its screen and the Bambu wiki write it.
fn error_code(error: u64) -> String {
    format!("{:04X}-{:04X}", error >> 16, error & 0xFFFF)
}

fn busy(state: &str) -> bool {
    matches!(state, "RUNNING" | "PREPARE" | "SLICING" | "PAUSE")
}

fn unreachable(_: LinkError) -> DriverError {
    DriverError::Unreachable
}

/// Reads a project and returns the plate it prints, checking every plate's
/// G-code against `limits`.
pub(crate) fn read_project(bytes: &[u8], limits: &FdmLimits) -> Result<String, DriverError> {
    let not_a_project =
        || DriverError::Refused("InputRejected: a Bambu printer prints .gcode.3mf projects".into());
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| not_a_project())?;
    let plates: Vec<String> = archive
        .file_names()
        .filter(|n| n.starts_with("Metadata/plate_") && n.ends_with(".gcode"))
        .map(str::to_owned)
        .collect();
    let Some(first) = plates.iter().min().cloned() else {
        return Err(not_a_project());
    };
    for plate in &plates {
        let mut gcode = String::new();
        archive
            .by_name(plate)
            .map_err(|_| not_a_project())?
            .read_to_string(&mut gcode)
            .map_err(|_| not_a_project())?;
        if let Err(violations) = limits.check(&scan_gcode(&gcode)) {
            return Err(DriverError::Refused(format!(
                "LimitExceeded: {violations:?}"
            )));
        }
    }
    Ok(first)
}

impl<L: Link> BambuDriver<L> {
    /// A driver talking to the printer through `link`.
    pub fn new(link: L, config: BambuConfig) -> Self {
        Self {
            link,
            config,
            staged: HashMap::new(),
            started: HashSet::new(),
            sequence: 0,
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
        self.link.report().map(|r| status_of(&r))
    }

    fn command(&mut self, command: &str, extra: Value) -> Result<(), LinkError> {
        self.sequence += 1;
        let mut print = json!({
            "sequence_id": self.sequence.to_string(),
            "command": command,
        });
        if let (Some(target), Value::Object(fields)) = (print.as_object_mut(), extra) {
            target.extend(fields);
        }
        self.link.request(&json!({ "print": print }))
    }

    fn control(&mut self, attempt: &AttemptId, command: &str) -> Result<(), DriverError> {
        let status = self.status().map_err(unreachable)?;
        if attempt_from_name(&status.name).as_ref() != Some(attempt) || !busy(&status.state) {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        self.command(command, json!({})).map_err(|e| match e {
            LinkError::NotDelivered(_) | LinkError::Unreachable(_) => DriverError::Unreachable,
            LinkError::Lost(message) => DriverError::Refused(message),
        })
    }
}

impl<L: Link> Driver for BambuDriver<L> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "bambu-lan".into(),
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
        let phase = match status.state.as_str() {
            "IDLE" | "FINISH" | "FAILED" => MachinePhase::Idle,
            "RUNNING" | "PREPARE" | "SLICING" => MachinePhase::Busy,
            "PAUSE" => MachinePhase::Paused,
            _ => MachinePhase::Unknown,
        };
        let state = match status.state.as_str() {
            "RUNNING" | "PREPARE" | "SLICING" => Some(AttemptState::Running),
            "PAUSE" => Some(AttemptState::Paused),
            "FINISH" => Some(AttemptState::Succeeded),
            "FAILED" => Some(AttemptState::Failed {
                reason: "MachineError".into(),
            }),
            _ => None,
        };
        let pause_reason = (status.state == "PAUSE" && status.error != 0)
            .then(|| format!("PrinterError {}", error_code(status.error)));
        // Prints that Terramold did not start belong to someone else.
        let attempt = attempt_from_name(&status.name)
            .zip(state)
            .map(|(id, state)| AttemptObservation {
                id,
                state,
                progress: status.progress,
                pause_reason,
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
        let plate = read_project(&input.bytes, &limits)?;
        self.staged.insert(
            input.name.clone(),
            Project {
                bytes: input.bytes.clone(),
                plate,
            },
        );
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
        let name = attempt_name(attempt);

        // Nothing has been sent yet, so any failure here had no effect.
        let Ok(status) = self.status() else {
            return rejected("Unreachable");
        };
        if status.name == name && busy(&status.state) {
            // This attempt already began, perhaps before the agent restarted.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        if busy(&status.state) {
            return rejected("MachineBusy");
        }
        let Some(project) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        let file = format!("{name}.gcode.3mf");
        if self.link.upload(&file, &project.bytes).is_err() {
            return rejected("InputRejected");
        }

        // The only request that makes the printer move.
        let md5 = hex::encode(Md5::digest(&project.bytes));
        let sent = self.command(
            "project_file",
            json!({
                "param": project.plate,
                "project_id": "0",
                "profile_id": "0",
                "task_id": "0",
                "subtask_id": "0",
                "subtask_name": name,
                "url": format!("ftp:///{file}"),
                "md5": md5,
                "timelapse": false,
                "bed_type": "auto",
                "bed_levelling": true,
                "flow_cali": false,
                "vibration_cali": false,
                "layer_inspect": false,
                "use_ams": self.config.use_ams,
            }),
        );
        match sent {
            Ok(()) => {
                self.started.insert(attempt.clone());
                StartOutcome::Accepted
            }
            Err(LinkError::NotDelivered(_) | LinkError::Unreachable(_)) => rejected("Unreachable"),
            Err(LinkError::Lost(_)) => StartOutcome::Indeterminate,
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "pause")
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "resume")
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "stop")
    }
}
