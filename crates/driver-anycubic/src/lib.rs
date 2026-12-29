//! Terramold driver that observes Anycubic Photon Mono X, Mono X 6K and
//! Mono SE printers over their LAN protocol on TCP port 6000.
//!
//! The protocol has no file upload, so prints start at the printer, from
//! its USB stick. The driver reports what the printer does so the Oficina
//! can show it and plan around it. Newer Anycubic printers speak only to
//! Anycubic's cloud; a Kobra running Rinkhals is reached through Moonraker.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use terramold_driver::{
    Description, Driver, DriverError, Execution, Observation, Operation, StagedInput,
    StartConfirmation, StartOutcome,
};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase};

/// The printer's TCP port.
pub const PORT: u16 = 6000;

/// Why the printer could not be reached.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// The request certainly did not reach the printer.
    #[error("the request was not delivered: {0}")]
    NotDelivered(String),
    /// No full answer arrived.
    #[error("no answer: {0}")]
    Lost(String),
}

/// The printer's command channel.
pub trait AnycubicLink {
    /// Sends `command`, such as `getstatus`, and returns the answer up to
    /// and including its final `,end`.
    fn request(&mut self, command: &str) -> Result<String, LinkError>;
}

/// The print the printer reported last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    /// The file it prints.
    pub file: String,
    /// Layers in the file.
    pub layers: u32,
    /// Percent done.
    pub percent: u32,
    /// The current layer.
    pub layer: u32,
}

/// A driver that observes one printer.
#[derive(Debug)]
pub struct AnycubicDriver<L> {
    link: L,
    print: Option<Print>,
}

impl<L: AnycubicLink> AnycubicDriver<L> {
    /// Creates a driver over a link.
    pub fn new(link: L) -> Self {
        Self { link, print: None }
    }

    /// The link.
    pub fn transport(&self) -> &L {
        &self.link
    }

    /// The print seen at the last observation, if one was running.
    pub fn last_print(&self) -> Option<&Print> {
        self.print.as_ref()
    }
}

impl<L: AnycubicLink> Driver for AnycubicDriver<L> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "anycubic-lan".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            integration: Integration::Observed,
            operations: vec![Operation::Observe],
            execution: Execution::Onboard,
            start_confirmation: StartConfirmation::Unconfirmed,
            idempotent_start: false,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let answer = self
            .link
            .request("getstatus")
            .map_err(|_| DriverError::Unreachable)?;
        let fields: Vec<&str> = answer.split(',').map(str::trim).collect();
        if fields.first() != Some(&"getstatus") || fields.len() < 3 {
            return Err(DriverError::Unreachable);
        }
        let phase = match fields[1] {
            "print" => MachinePhase::Busy,
            "pause" => MachinePhase::Paused,
            "stop" | "finish" => MachinePhase::Idle,
            _ => MachinePhase::Unknown,
        };
        let number = |i: usize| fields.get(i).and_then(|f| f.parse().ok()).unwrap_or(0);
        self.print = (fields.len() > 6).then(|| Print {
            file: fields[2].split('/').next().unwrap_or_default().to_owned(),
            layers: number(3),
            percent: number(4),
            layer: number(5),
        });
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

/// The printer's TCP channel on the local network. Each request uses its
/// own connection, as the printer expects.
#[derive(Debug, Clone)]
pub struct TcpLink {
    host: String,
}

impl TcpLink {
    /// A link to the printer at `host`.
    pub fn new(host: &str) -> Self {
        Self { host: host.into() }
    }
}

impl AnycubicLink for TcpLink {
    fn request(&mut self, command: &str) -> Result<String, LinkError> {
        let fail = |e: std::io::Error| LinkError::NotDelivered(e.to_string());
        let address = (self.host.as_str(), PORT)
            .to_socket_addrs()
            .map_err(fail)?
            .next()
            .ok_or_else(|| LinkError::NotDelivered(format!("{} has no address", self.host)))?;
        let mut stream =
            TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(fail)?;
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(fail)?;
        stream.write_all(command.as_bytes()).map_err(fail)?;
        let mut answer = Vec::new();
        let mut byte = [0u8; 256];
        while !answer.ends_with(b",end") {
            let n = stream
                .read(&mut byte)
                .map_err(|e| LinkError::Lost(e.to_string()))?;
            if n == 0 {
                return Err(LinkError::Lost("the printer closed the connection".into()));
            }
            answer.extend_from_slice(&byte[..n]);
            if answer.len() > 64 * 1024 {
                return Err(LinkError::Lost("the answer never ended".into()));
            }
        }
        Ok(String::from_utf8_lossy(&answer).into_owned())
    }
}
