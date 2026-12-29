//! Terramold driver for resin printers with a ChiTu Wi-Fi board, such as
//! the Anycubic Photon and Photon S and many printers built on ChiTu
//! mainboards, over the board's UDP protocol on port 3000.
//!
//! The protocol has no password, so the board should only be on a trusted
//! network. A resin printer has no motion the agent could check: it
//! projects layers its slicer already computed and its firmware refuses
//! files made for another model. The driver checks the file's digest and
//! leaves those checks to the printer.
//!
//! Each attempt uploads its own copy, named after the attempt (see
//! [`attempt_file`]); a board that already holds an attempt's file has
//! begun that attempt, so the driver never starts it twice.

use std::collections::{HashMap, HashSet};
use std::net::UdpSocket;
use std::time::Duration;

use terramold_driver::{
    AttemptObservation, AttemptState, Description, Driver, DriverError, Execution, Observation,
    Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_http::{decode_attempt, encode_attempt};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

/// The board's UDP port.
pub const PORT: u16 = 3000;

/// The prefix of every file the driver creates.
const PREFIX: &str = "tm-";

/// Bytes of file data in one packet, as the protocol recommends.
const CHUNK: usize = 1280;

/// How often one chunk may be sent again before the upload is given up.
const RESENDS: u32 = 5;

/// Why the board could not be reached or did not take a request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// The request certainly did not reach the board.
    #[error("the request was not delivered: {0}")]
    NotDelivered(String),
    /// The request may or may not have reached the board.
    #[error("no answer: {0}")]
    Lost(String),
}

/// The board's UDP interface.
pub trait ChituLink {
    /// Sends a text command, such as `M4000`, and returns the answer up to
    /// and including its final `ok` or error line.
    fn command(&mut self, line: &str) -> Result<String, LinkError>;
    /// Sends one packet of file data and returns the board's answer.
    fn write(&mut self, packet: &[u8]) -> Result<String, LinkError>;
}

/// Settings of one printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChituConfig {
    /// The extension of the files it prints, such as `ctb`, `photon` or
    /// `pws`.
    pub extension: String,
}

impl Default for ChituConfig {
    fn default() -> Self {
        Self {
            extension: "ctb".into(),
        }
    }
}

/// The file an attempt prints.
pub fn attempt_file(attempt: &AttemptId, extension: &str) -> String {
    format!("{PREFIX}{}.{extension}", encode_attempt(attempt))
}

fn attempt_of(file: &str) -> Option<AttemptId> {
    let name = file.trim_start_matches(['/', ':']);
    let (stem, _) = name.strip_prefix(PREFIX)?.rsplit_once('.')?;
    decode_attempt(stem)
}

/// One packet of file data: the data, its offset in the file (four bytes,
/// little-endian), an XOR of everything before, and the mark `0x83`.
pub fn packet(data: &[u8], offset: u32) -> Vec<u8> {
    let mut packet = Vec::with_capacity(data.len() + 6);
    packet.extend_from_slice(data);
    packet.extend_from_slice(&offset.to_le_bytes());
    let check = packet.iter().fold(0u8, |a, b| a ^ b);
    packet.push(check);
    packet.push(0x83);
    packet
}

/// What `M4000` reports about the open file.
struct Status {
    position: u64,
    size: u64,
    paused: bool,
}

impl Status {
    fn parse(answer: &str) -> Option<Self> {
        let d = answer
            .split_whitespace()
            .find_map(|part| part.strip_prefix("D:"))?;
        let mut parts = d.split('/');
        Some(Self {
            position: parts.next()?.parse().ok()?,
            size: parts.next()?.parse().ok()?,
            paused: parts.next().is_some_and(|p| p == "1"),
        })
    }

    fn progress(&self) -> f64 {
        if self.size == 0 {
            0.0
        } else {
            (self.position as f64 / self.size as f64).clamp(0.0, 1.0)
        }
    }
}

/// A driver for one printer with a ChiTu Wi-Fi board.
#[derive(Debug)]
pub struct ChituDriver<L> {
    link: L,
    config: ChituConfig,
    staged: HashMap<String, StagedInput>,
    started: HashSet<AttemptId>,
    cancelled: HashSet<AttemptId>,
    last: Option<(AttemptId, f64)>,
}

impl<L: ChituLink> ChituDriver<L> {
    /// Creates a driver over a link.
    pub fn new(link: L, config: ChituConfig) -> Self {
        Self {
            link,
            config,
            staged: HashMap::new(),
            started: HashSet::new(),
            cancelled: HashSet::new(),
            last: None,
        }
    }

    /// The link.
    pub fn transport(&self) -> &L {
        &self.link
    }

    /// The link, mutably.
    pub fn transport_mut(&mut self) -> &mut L {
        &mut self.link
    }

    fn ask(&mut self, line: &str) -> Result<String, DriverError> {
        self.link
            .command(line)
            .map_err(|_| DriverError::Unreachable)
    }

    fn status(&mut self) -> Result<(Status, Option<String>), DriverError> {
        let answer = self.ask("M4000")?;
        let status = Status::parse(&answer).ok_or(DriverError::Unreachable)?;
        if status.size == 0 {
            return Ok((status, None));
        }
        let file = self.ask("M4006")?;
        let file = file
            .split('\'')
            .nth(1)
            .filter(|f| !f.is_empty())
            .map(str::to_owned);
        Ok((status, file))
    }

    /// The files on the board and their sizes.
    fn files(&mut self) -> Result<HashMap<String, u64>, DriverError> {
        let list = self.ask("M20")?;
        Ok(list
            .lines()
            .map(str::trim)
            .take_while(|l| *l != "End file list")
            .skip_while(|l| *l != "Begin file list")
            .skip(1)
            .filter_map(|l| {
                let (name, size) = l.rsplit_once(' ')?;
                Some((name.to_owned(), size.parse().ok()?))
            })
            .collect())
    }

    fn control(&mut self, attempt: &AttemptId, line: &str) -> Result<(), DriverError> {
        let (_, file) = self.status()?;
        if file.as_deref().and_then(attempt_of).as_ref() != Some(attempt) {
            return Err(DriverError::Refused("NotCurrentAttempt".into()));
        }
        let answer = self.ask(line)?;
        if answer.contains("Error") {
            return Err(DriverError::Refused(answer.trim().to_owned()));
        }
        Ok(())
    }

    fn upload(&mut self, file: &str, bytes: &[u8]) -> Result<(), &'static str> {
        let lost = |_| "Unreachable";
        self.link.command("M22").map_err(lost)?;
        let open = self.link.command(&format!("M28 {file}")).map_err(lost)?;
        if open.contains("Error") {
            return Err("MachineBusy");
        }
        let mut offset = 0usize;
        let mut resends = 0;
        while offset < bytes.len() {
            let end = (offset + CHUNK).min(bytes.len());
            let at = u32::try_from(offset).map_err(|_| "InputRejected")?;
            let answer = match self.link.write(&packet(&bytes[offset..end], at)) {
                Ok(answer) => answer,
                Err(_) => {
                    let _ = self.link.command("M29");
                    return Err("Unreachable");
                }
            };
            if let Some(again) = answer.trim().strip_prefix("resend ") {
                resends += 1;
                let again: usize = again.trim().parse().unwrap_or(offset);
                if resends > RESENDS || again > offset {
                    let _ = self.link.command("M29");
                    return Err("InputRejected");
                }
                offset = again;
                continue;
            }
            if answer.contains("Error") {
                let _ = self.link.command("M29");
                return Err("InputRejected");
            }
            resends = 0;
            offset = end;
        }
        let closed = self.link.command("M29").map_err(lost)?;
        if !closed.contains("Done saving") {
            return Err("InputRejected");
        }
        // The board cannot hash a file, so at least its size must match.
        let files = self.files().map_err(|_| "Unreachable")?;
        if files.get(file) != Some(&(bytes.len() as u64)) {
            return Err("InputRejected");
        }
        Ok(())
    }
}

impl<L: ChituLink> Driver for ChituDriver<L> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "chitu-wifi".into(),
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
        let (status, file) = self.status()?;
        if status.size > 0 {
            let phase = if status.paused {
                MachinePhase::Paused
            } else {
                MachinePhase::Busy
            };
            let attempt = file.as_deref().and_then(attempt_of).map(|id| {
                self.last = Some((id.clone(), status.progress()));
                AttemptObservation {
                    id,
                    state: if status.paused {
                        AttemptState::Paused
                    } else {
                        AttemptState::Running
                    },
                    progress: status.progress(),
                    pause_reason: None,
                }
            });
            return Ok(Observation { phase, attempt });
        }
        // The board forgets a print once it ends, so its end is told from
        // the last thing seen of it.
        let attempt = self.last.as_ref().map(|(id, progress)| {
            let state = if self.cancelled.contains(id) {
                AttemptState::Cancelled
            } else if *progress >= 0.99 {
                AttemptState::Succeeded
            } else {
                AttemptState::Failed {
                    reason: "PrintStopped".into(),
                }
            };
            let progress = if state == AttemptState::Succeeded {
                1.0
            } else {
                *progress
            };
            AttemptObservation {
                id: id.clone(),
                state,
                progress,
                pause_reason: None,
            }
        });
        Ok(Observation {
            phase: MachinePhase::Idle,
            attempt,
        })
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        if !digest::matches(&input.bytes, &input.digest) {
            return Err(DriverError::DigestMismatch);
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
        let file = attempt_file(attempt, &self.config.extension);
        let Ok((status, current)) = self.status() else {
            return rejected("Unreachable");
        };
        let Ok(files) = self.files() else {
            return rejected("Unreachable");
        };
        if current.as_deref() == Some(file.as_str()) || files.contains_key(&file) {
            // The file exists only once its attempt began.
            self.started.insert(attempt.clone());
            return StartOutcome::Accepted;
        }
        if status.size > 0 {
            return rejected("MachineBusy");
        }
        let Some(staged) = self.staged.get(input).cloned() else {
            return rejected("InputRejected");
        };
        if let Err(reason) = self.upload(&file, &staged.bytes) {
            return rejected(reason);
        }
        // The only command that makes the printer move.
        match self.link.command(&format!("M6030 '{file}'")) {
            Ok(answer) if answer.contains("Error") => rejected("MachineRefused"),
            Ok(_) => {
                self.started.insert(attempt.clone());
                self.last = Some((attempt.clone(), 0.0));
                StartOutcome::Accepted
            }
            Err(LinkError::NotDelivered(_)) => rejected("Unreachable"),
            Err(LinkError::Lost(_)) => {
                self.started.insert(attempt.clone());
                StartOutcome::Indeterminate
            }
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "M25")
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "M24")
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        // M33 I5 stops at once and lifts the plate out of the vat.
        self.control(attempt, "M33 I5")?;
        self.cancelled.insert(attempt.clone());
        Ok(())
    }
}

/// The board's UDP interface on the local network.
#[derive(Debug)]
pub struct UdpLink {
    socket: UdpSocket,
}

impl UdpLink {
    /// Opens a link to the board at `host`.
    pub fn connect(host: &str) -> Result<Self, LinkError> {
        let fail = |e: std::io::Error| LinkError::NotDelivered(e.to_string());
        let socket = UdpSocket::bind(("0.0.0.0", 0)).map_err(fail)?;
        socket.connect((host, PORT)).map_err(fail)?;
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(fail)?;
        Ok(Self { socket })
    }

    fn exchange(&mut self, bytes: &[u8], done: fn(&str) -> bool) -> Result<String, LinkError> {
        self.socket
            .send(bytes)
            .map_err(|e| LinkError::NotDelivered(e.to_string()))?;
        let mut answer = String::new();
        let mut buffer = [0u8; 2048];
        loop {
            let n = self
                .socket
                .recv(&mut buffer)
                .map_err(|e| LinkError::Lost(e.to_string()))?;
            answer.push_str(&String::from_utf8_lossy(&buffer[..n]));
            if done(&answer) {
                return Ok(answer);
            }
        }
    }
}

impl ChituLink for UdpLink {
    fn command(&mut self, line: &str) -> Result<String, LinkError> {
        let list = line == "M20";
        let done = if list {
            (|a: &str| a.contains("ok L:")) as fn(&str) -> bool
        } else {
            |a: &str| {
                a.lines()
                    .any(|l| l.starts_with("ok") || l.starts_with("Error"))
            }
        };
        self.exchange(line.as_bytes(), done)
    }

    fn write(&mut self, packet: &[u8]) -> Result<String, LinkError> {
        self.exchange(packet, |a| !a.is_empty())
    }
}
