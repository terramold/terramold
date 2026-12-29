//! Older FlashForge printers (Adventurer 3 and 4, Finder, Guider, Dreamer)
//! over their TCP interface on port 8899.
//!
//! The interface takes G-code-like commands prefixed with `~` and answers
//! in text that ends with `ok`. Its file transfer is not documented well
//! enough to trust with a production input, so this driver only observes:
//! a person starts prints on the printer, or from a USB stick.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use terramold_driver::{
    Description, Driver, DriverError, Execution, Observation, Operation, StagedInput,
    StartConfirmation, StartOutcome,
};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase};

use crate::LinkError;

/// The port of the TCP interface.
pub const TCP_PORT: u16 = 8899;

/// A command channel to an older printer.
pub trait LegacyLink {
    /// Sends `command`, such as `~M119`, and returns the whole answer up
    /// to and including its final `ok`.
    fn command(&mut self, command: &str) -> Result<String, LinkError>;
}

/// The TCP interface of a printer on the local network.
#[derive(Debug)]
pub struct TcpLink {
    reader: BufReader<TcpStream>,
}

impl TcpLink {
    /// Connects to `host` on port 8899.
    pub fn connect(host: &str) -> Result<Self, LinkError> {
        let fail = |e: std::io::Error| LinkError::NotDelivered(e.to_string());
        let address = (host, TCP_PORT)
            .to_socket_addrs()
            .map_err(fail)?
            .next()
            .ok_or_else(|| LinkError::NotDelivered(format!("{host} has no address")))?;
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(fail)?;
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(fail)?;
        Ok(Self {
            reader: BufReader::new(stream),
        })
    }
}

impl LegacyLink for TcpLink {
    fn command(&mut self, command: &str) -> Result<String, LinkError> {
        let lost = |e: std::io::Error| LinkError::Lost(e.to_string());
        self.reader
            .get_mut()
            .write_all(format!("{command}\r\n").as_bytes())
            .map_err(lost)?;
        let mut answer = String::new();
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line).map_err(lost)? == 0 {
                return Err(LinkError::Lost("the printer closed the connection".into()));
            }
            answer.push_str(&line);
            if line.trim() == "ok" {
                return Ok(answer);
            }
        }
    }
}

/// A driver that observes an older printer.
#[derive(Debug)]
pub struct LegacyDriver<L> {
    link: L,
    controlling: bool,
    progress: Option<f64>,
}

impl<L: LegacyLink> LegacyDriver<L> {
    /// Creates a driver over a link.
    pub fn new(link: L) -> Self {
        Self {
            link,
            controlling: false,
            progress: None,
        }
    }

    /// Progress of the print the printer runs, from its last observation.
    pub fn progress(&self) -> Option<f64> {
        self.progress
    }

    fn ask(&mut self, command: &str) -> Result<String, DriverError> {
        if !self.controlling {
            self.link
                .command("~M601 S1")
                .map_err(|_| DriverError::Unreachable)?;
            self.controlling = true;
        }
        self.link.command(command).map_err(|_| {
            self.controlling = false;
            DriverError::Unreachable
        })
    }
}

fn field<'a>(answer: &'a str, name: &str) -> Option<&'a str> {
    answer
        .lines()
        .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))
        .map(str::trim)
}

impl<L: LegacyLink> Driver for LegacyDriver<L> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "flashforge-legacy".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            integration: Integration::Observed,
            operations: vec![Operation::Observe],
            execution: Execution::Onboard,
            start_confirmation: StartConfirmation::Unconfirmed,
            idempotent_start: false,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let status = self.ask("~M119")?;
        let phase = match field(&status, "MachineStatus") {
            Some("READY" | "BUILDING_COMPLETED") => MachinePhase::Idle,
            Some("BUILDING_FROM_SD" | "BUSY") => MachinePhase::Busy,
            Some("PAUSED") => MachinePhase::Paused,
            _ => MachinePhase::Unknown,
        };
        self.progress = None;
        if matches!(phase, MachinePhase::Busy | MachinePhase::Paused) {
            let printing = self.ask("~M27")?;
            self.progress = printing.lines().find_map(|line| {
                let bytes = line.trim().strip_prefix("SD printing byte ")?;
                let (done, total) = bytes.split_once('/')?;
                let (done, total): (f64, f64) = (done.parse().ok()?, total.parse().ok()?);
                (total > 0.0).then(|| (done / total).clamp(0.0, 1.0))
            });
        }
        Ok(Observation {
            phase,
            attempt: None,
        })
    }

    fn stage(&mut self, _: &StagedInput) -> Result<(), DriverError> {
        Err(DriverError::Unsupported(Operation::Stage))
    }

    fn start(&mut self, _: &StartPermit, _: &str) -> StartOutcome {
        StartOutcome::Rejected {
            reason: "NotSupported".into(),
        }
    }

    fn pause(&mut self, _: &AttemptId) -> Result<(), DriverError> {
        Err(DriverError::Unsupported(Operation::Pause))
    }

    fn resume(&mut self, _: &AttemptId) -> Result<(), DriverError> {
        Err(DriverError::Unsupported(Operation::Resume))
    }

    fn cancel(&mut self, _: &AttemptId) -> Result<(), DriverError> {
        Err(DriverError::Unsupported(Operation::Cancel))
    }
}
