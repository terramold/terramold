//! Terramold driver for Formlabs printers (Form 3, Form 4, Fuse) through
//! the [Formlabs Local API](https://formlabs.com/support/Formlabs-Local-API/)
//! that PreFormServer serves on the agent's computer.
//!
//! Formlabs printers have no open network interface of their own, so the
//! driver hands work to PreFormServer: it loads the attempt's `.form` scene,
//! prepared in PreForm for that printer and material, and sends it to the
//! printer's queue under the attempt's name. A person starts it at the
//! printer after checking the tank and build platform, so starts are never
//! confirmed by the driver.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{Value, json};
use terramold_driver::{
    Description, Driver, DriverError, Execution, Observation, Operation, StagedInput,
    StartConfirmation, StartOutcome,
};
use terramold_driver_http::encode_attempt;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

pub use terramold_driver_http::{HttpTransport, Transport, TransportError};

/// The port the examples of the Local API use; PreFormServer listens on
/// the port it is started with.
pub const DEFAULT_PORT: u16 = 44388;

/// Settings of one printer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FormlabsConfig {
    /// The printer's serial name, such as `Form4-CalmBear`, or its address.
    pub printer: String,
    /// Where scenes are saved for PreFormServer to load.
    pub inbox: PathBuf,
}

/// A driver for one Formlabs printer.
#[derive(Debug)]
pub struct FormlabsDriver<T> {
    transport: T,
    config: FormlabsConfig,
    staged: HashMap<String, Vec<u8>>,
    queued: HashSet<AttemptId>,
}

/// The name an attempt's print carries in the printer's queue.
pub fn job_name(attempt: &AttemptId) -> String {
    format!("tm-{}", encode_attempt(attempt))
}

impl<T: Transport> FormlabsDriver<T> {
    /// Creates a driver over a transport to PreFormServer.
    pub fn new(transport: T, config: FormlabsConfig) -> Self {
        Self {
            transport,
            config,
            staged: HashMap::new(),
            queued: HashSet::new(),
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

    fn phase(&mut self) -> Result<MachinePhase, DriverError> {
        let path = format!("/devices/{}/", self.config.printer);
        let body = self
            .transport
            .get(&path)
            .map_err(|_| DriverError::Unreachable)?;
        let device: Value = serde_json::from_slice(&body).map_err(|_| DriverError::Unreachable)?;
        if device["is_connected"] == false {
            return Ok(MachinePhase::Offline);
        }
        let status = device["status"].as_str().unwrap_or_default().to_uppercase();
        Ok(if status.contains("ERROR") || status.contains("FAULT") {
            MachinePhase::Error
        } else if status.contains("PAUSE") {
            MachinePhase::Paused
        } else if status.contains("PRINT")
            || status.contains("PREHEAT")
            || status.contains("FILL")
            || status.contains("BUSY")
        {
            MachinePhase::Busy
        } else if status.contains("IDLE") || status.contains("READY") || status == "ONLINE" {
            MachinePhase::Idle
        } else {
            MachinePhase::Unknown
        })
    }
}

impl<T: Transport> Driver for FormlabsDriver<T> {
    fn describe(&self) -> Description {
        Description {
            driver_type: "formlabs".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            integration: Integration::Controlled,
            operations: vec![Operation::Observe, Operation::Stage, Operation::Start],
            execution: Execution::Onboard,
            start_confirmation: StartConfirmation::Unconfirmed,
            idempotent_start: false,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        Ok(Observation {
            phase: self.phase()?,
            attempt: None,
        })
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        if !digest::matches(&input.bytes, &input.digest) {
            return Err(DriverError::DigestMismatch);
        }
        // A .form scene is a zip archive made by PreForm, which already
        // checked it against the printer and material.
        if !input.bytes.starts_with(b"PK\x03\x04") {
            return Err(DriverError::Refused(
                "InputRejected: a Formlabs printer takes .form scenes from PreForm".into(),
            ));
        }
        self.staged.insert(input.name.clone(), input.bytes.clone());
        Ok(())
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        let attempt = permit.attempt();
        if self.queued.contains(attempt) {
            return StartOutcome::Indeterminate;
        }
        let rejected = |reason: &str| StartOutcome::Rejected {
            reason: reason.to_owned(),
        };
        match self.phase() {
            Ok(MachinePhase::Idle | MachinePhase::Unknown) => {}
            Ok(MachinePhase::Busy | MachinePhase::Paused) => return rejected("MachineBusy"),
            Ok(_) => return rejected("MachineNotReady"),
            Err(_) => return rejected("Unreachable"),
        }
        let Some(bytes) = self.staged.get(input) else {
            return rejected("InputRejected");
        };
        let name = job_name(attempt);
        let file = self.config.inbox.join(format!("{name}.form"));
        let saved =
            std::fs::create_dir_all(&self.config.inbox).and_then(|()| std::fs::write(&file, bytes));
        if saved.is_err() {
            return rejected("InputRejected");
        }
        let loaded = self
            .transport
            .post("/load-form/", &json!({ "file": file.to_string_lossy() }));
        let scene: Value = match loaded {
            Ok(body) => serde_json::from_slice(&body).unwrap_or_default(),
            Err(TransportError::NotDelivered(_)) => return rejected("Unreachable"),
            Err(_) => return rejected("InputRejected"),
        };
        let Some(scene) = scene["id"].as_str() else {
            return rejected("InputRejected");
        };
        let print = json!({ "printer": self.config.printer, "job_name": name });
        match self
            .transport
            .post(&format!("/scene/{scene}/print/"), &print)
        {
            Ok(_) | Err(TransportError::NoAnswer(_)) => {
                self.queued.insert(attempt.clone());
                StartOutcome::Indeterminate
            }
            Err(TransportError::NotDelivered(_)) => rejected("Unreachable"),
            Err(TransportError::Status { .. }) => rejected("MachineRefused"),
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
