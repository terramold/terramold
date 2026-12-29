//! Terramold drivers for machines on a serial line: printers with
//! [Marlin](https://marlinfw.org/) and other RepRap firmwares, and CNC
//! machines and lasers with [GRBL](https://github.com/gnea/grbl).
//!
//! The driver streams the input one line at a time and sends the next line
//! only once the firmware has answered the last, so nothing waits in a
//! buffer when an attempt is paused or stopped. Marlin lines carry a number
//! and a checksum, and the firmware asks again for any line it did not read.
//! A last line that is answered only once every move has finished marks the
//! end of the attempt.
//!
//! A serial line keeps no record of what it ran: an agent that restarts
//! cannot recognise an earlier attempt, and the machine stops when the
//! sender does. When the line is lost during an attempt, the attempt has
//! failed and the machine is stopped as soon as it answers again.

pub mod discover;
mod port;
pub mod protocol;
mod worker;

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_model::fdm::{FdmLimits, scan_gcode};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

#[cfg(feature = "system-ports")]
pub use port::open;
pub use port::{Port, StreamPort, connect};
use worker::{Action, Command, Firmware, RunState, Shared, Worker};

/// Marlin commands that change settings or turn safety checks off.
const MARLIN_SETTINGS: [&str; 5] = ["M211", "M302", "M500", "M502", "M997"];

/// GRBL `$` commands that move the machine rather than change a setting.
const GRBL_MOTION: [&str; 2] = ["$H", "$J="];

/// Timing of the serial link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkConfig {
    /// How long the firmware may stay silent after a line before the link
    /// counts as lost. Marlin's `busy` reports during long moves extend it.
    pub reply_timeout: Duration,
    /// How often the firmware is asked for its state while nothing runs.
    pub heartbeat_interval: Duration,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            reply_timeout: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(2),
        }
    }
}

/// Safety limits of a GRBL machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrblLimits {
    /// The highest spindle speed or laser power (`S` word) an input may set.
    pub max_spindle_speed: f64,
}

/// The firmware a driver talks to, with the machine's safety limits. The
/// driver checks every input against them again and refuses inputs when
/// they are not set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dialect {
    /// Marlin and other RepRap firmwares.
    Marlin {
        /// The printer's temperature limits.
        fdm_limits: Option<FdmLimits>,
    },
    /// GRBL 1.1.
    Grbl {
        /// The machine's limits.
        limits: Option<GrblLimits>,
    },
}

impl Dialect {
    fn firmware(self) -> Firmware {
        match self {
            Self::Marlin { .. } => Firmware::Marlin,
            Self::Grbl { .. } => Firmware::Grbl,
        }
    }

    /// Checks the input against the limits and returns its lines.
    fn check(self, text: &str) -> Result<Vec<String>, DriverError> {
        let refused = |reason: String| DriverError::Refused(reason);
        let firmware = self.firmware();
        let lines: Vec<String> = text.lines().filter_map(|l| firmware.clean(l)).collect();
        match self {
            Self::Marlin { fdm_limits } => {
                let limits = fdm_limits.ok_or_else(|| refused("MissingLimits".into()))?;
                if let Err(violations) = limits.check(&scan_gcode(text)) {
                    return Err(refused(format!("LimitExceeded: {violations:?}")));
                }
                let setting = lines.iter().find(|line| {
                    let word = line.split_whitespace().next().unwrap_or_default();
                    MARLIN_SETTINGS.contains(&word.to_ascii_uppercase().as_str())
                });
                if let Some(line) = setting {
                    return Err(refused(format!("SettingsChange: {line}")));
                }
            }
            Self::Grbl { limits } => {
                let limits = limits.ok_or_else(|| refused("MissingLimits".into()))?;
                let setting = lines.iter().find(|line| {
                    line.starts_with('$') && !GRBL_MOTION.iter().any(|m| line.starts_with(m))
                });
                if let Some(line) = setting {
                    return Err(refused(format!("SettingsChange: {line}")));
                }
                let peak = lines
                    .iter()
                    .filter_map(|l| spindle_speed(l))
                    .fold(0.0, f64::max);
                if peak > limits.max_spindle_speed {
                    return Err(refused(format!(
                        "LimitExceeded: spindle speed {peak} above {}",
                        limits.max_spindle_speed
                    )));
                }
            }
        }
        if lines.is_empty() {
            return Err(refused("EmptyInput".into()));
        }
        Ok(lines)
    }
}

/// The highest `S` word in a cleaned GRBL line.
fn spindle_speed(line: &str) -> Option<f64> {
    let mut peak: Option<f64> = None;
    let mut rest = line;
    while let Some(at) = rest.find('S') {
        rest = &rest[at + 1..];
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(rest.len());
        if let Ok(value) = rest[..end].parse::<f64>() {
            peak = Some(peak.map_or(value, |p| p.max(value)));
        }
    }
    peak
}

/// A driver for one machine on a serial line.
#[derive(Debug)]
pub struct SerialDriver {
    dialect: Dialect,
    shared: Arc<Mutex<Shared>>,
    commands: Sender<Command>,
    worker: Option<JoinHandle<()>>,
    staged: HashMap<String, Vec<String>>,
    started: HashSet<AttemptId>,
}

impl SerialDriver {
    /// Creates a driver that talks to a firmware over `port`, such as one
    /// returned by [`open`]. The link counts as up once the firmware
    /// answers.
    pub fn new(port: impl Port, dialect: Dialect, link: LinkConfig) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (commands, receiver) = mpsc::channel();
        let worker = Worker::new(port, dialect.firmware(), link, shared.clone(), receiver);
        let worker = thread::Builder::new()
            .name("terramold-serial".into())
            .spawn(move || worker.run())
            .ok();
        Self {
            dialect,
            shared,
            commands,
            worker,
            staged: HashMap::new(),
            started: HashSet::new(),
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn control(&mut self, attempt: &AttemptId, action: Action) -> Result<(), DriverError> {
        {
            let shared = self.shared();
            let current = shared
                .run
                .as_ref()
                .is_some_and(|r| r.attempt == *attempt && r.state.active());
            if !current {
                return Err(DriverError::Refused("NotCurrentAttempt".into()));
            }
            if !shared.link_up {
                return Err(DriverError::Unreachable);
            }
        }
        let (reply, answer) = mpsc::channel();
        self.commands
            .send(Command::Control { action, reply })
            .map_err(|_| DriverError::Unreachable)?;
        answer.recv().map_err(|_| DriverError::Unreachable)
    }
}

impl Drop for SerialDriver {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Driver for SerialDriver {
    fn describe(&self) -> Description {
        let driver_type = match self.dialect {
            Dialect::Marlin { .. } => "marlin-serial",
            Dialect::Grbl { .. } => "grbl",
        };
        Description {
            driver_type: driver_type.into(),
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
            idempotent_start: false,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let shared = self.shared();
        if !shared.link_up {
            return Err(DriverError::Unreachable);
        }
        let run_state = shared.run.as_ref().map(|r| r.state.clone());
        let phase = if shared.fault.is_some() {
            MachinePhase::Error
        } else {
            match run_state {
                Some(RunState::Running) => MachinePhase::Busy,
                Some(RunState::Paused) => MachinePhase::Paused,
                _ => MachinePhase::Idle,
            }
        };
        let attempt = shared.run.as_ref().map(|run| {
            let state = match &run.state {
                RunState::Running => AttemptState::Running,
                RunState::Paused => AttemptState::Paused,
                RunState::Succeeded => AttemptState::Succeeded,
                RunState::Cancelled => AttemptState::Cancelled,
                RunState::Failed(reason) => AttemptState::Failed {
                    reason: reason.clone(),
                },
            };
            let progress = if state == AttemptState::Succeeded {
                1.0
            } else {
                run.acked as f64 / run.total.max(1) as f64
            };
            AttemptObservation {
                id: run.attempt.clone(),
                state,
                progress,
                pause_reason: None,
            }
        });
        Ok(Observation { phase, attempt })
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        if !digest::matches(&input.bytes, &input.digest) {
            return Err(DriverError::DigestMismatch);
        }
        let mut lines = self.dialect.check(&String::from_utf8_lossy(&input.bytes))?;
        if !self.shared().link_up {
            return Err(DriverError::Unreachable);
        }
        lines.push(self.dialect.firmware().final_line().to_owned());
        self.staged.insert(input.name.clone(), lines);
        Ok(())
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        let attempt = permit.attempt();
        if self.started.contains(attempt) {
            return StartOutcome::Accepted;
        }
        let Some(lines) = self.staged.get(input).cloned() else {
            return StartOutcome::Rejected {
                reason: "InputRejected".into(),
            };
        };
        let (reply, answer) = mpsc::channel();
        let command = Command::Start {
            attempt: attempt.clone(),
            lines,
            reply,
        };
        if self.commands.send(command).is_err() {
            return StartOutcome::Rejected {
                reason: "Unreachable".into(),
            };
        }
        // The sender answers once the first line is answered or the link
        // is given up, so this wait is bounded by the reply timeout.
        let outcome = answer.recv().unwrap_or(StartOutcome::Indeterminate);
        if !matches!(outcome, StartOutcome::Rejected { .. }) {
            self.started.insert(attempt.clone());
        }
        outcome
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, Action::Pause)
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, Action::Resume)
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, Action::Cancel)
    }
}
