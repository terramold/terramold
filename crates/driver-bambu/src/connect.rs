//! Printing on a Bambu Lab printer through
//! [Bambu Connect](https://wiki.bambulab.com/en/software/bambu-connect),
//! the hand-off app Bambu provides for third-party software.
//!
//! Bambu Connect needs neither Developer Mode nor LAN-only mode, so the
//! printer keeps working with Bambu Handy and the cloud. The driver saves
//! each attempt's `.gcode.3mf` project, checked against the printer's
//! limits, and opens it in Bambu Connect with the documented
//! `bambu-connect://import-file` link. A person confirms the print there,
//! so starts are never confirmed by the driver itself.
//!
//! When the printer is also reachable on the local network, the driver
//! observes it there and recognises the attempt by its print name.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use terramold_driver::{
    Description, Driver, DriverError, Execution, Observation, Operation, StagedInput,
    StartConfirmation, StartOutcome,
};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Integration, MachinePhase, digest};

use crate::{BambuConfig, BambuDriver, Link, attempt_name, read_project};

/// Opens a link with the app that handles it.
pub trait Launcher {
    /// Opens `url`, or says why it could not.
    fn open(&mut self, url: &str) -> Result<(), String>;
}

/// Opens links with the system: `open` on macOS, the URL handler on
/// Windows and `xdg-open` elsewhere.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemLauncher;

impl Launcher for SystemLauncher {
    fn open(&mut self, url: &str) -> Result<(), String> {
        let mut command = if cfg!(target_os = "macos") {
            std::process::Command::new("open")
        } else if cfg!(windows) {
            let mut c = std::process::Command::new("rundll32");
            c.arg("url.dll,FileProtocolHandler");
            c
        } else {
            std::process::Command::new("xdg-open")
        };
        let status = command
            .arg(url)
            .status()
            .map_err(|e| format!("cannot open Bambu Connect: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("cannot open Bambu Connect: {status}"))
        }
    }
}

/// The link that opens a project in Bambu Connect, as Bambu documents it.
pub fn import_url(path: &str, name: &str) -> String {
    format!(
        "bambu-connect://import-file?path={}&name={}&version=1.0.0",
        encode(path),
        encode(name)
    )
}

/// Encodes like JavaScript's `encodeURIComponent`, as Bambu asks.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Settings of one printer reached through Bambu Connect.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConnectConfig {
    /// Limits every project is checked against.
    pub fdm_limits: Option<FdmLimits>,
    /// The folder projects are saved in for Bambu Connect to read.
    pub inbox: PathBuf,
}

/// A Bambu Lab printer reached through Bambu Connect, observed on the
/// local network when `L` can reach it.
#[derive(Debug)]
pub struct ConnectDriver<L, H> {
    launcher: H,
    observer: Option<BambuDriver<L>>,
    config: ConnectConfig,
    staged: HashMap<String, Vec<u8>>,
    handed: HashSet<AttemptId>,
}

impl<L: Link, H: Launcher> ConnectDriver<L, H> {
    /// A driver that opens projects with `launcher` and, when given a
    /// `link`, observes the printer through it.
    pub fn new(launcher: H, link: Option<L>, config: ConnectConfig) -> Self {
        let observer = link.map(|link| {
            BambuDriver::new(
                link,
                BambuConfig {
                    fdm_limits: config.fdm_limits,
                    use_ams: false,
                },
            )
        });
        Self {
            launcher,
            observer,
            config,
            staged: HashMap::new(),
            handed: HashSet::new(),
        }
    }

    /// The launcher.
    pub fn launcher(&self) -> &H {
        &self.launcher
    }

    /// The link the printer is observed through, if any.
    pub fn observer_mut(&mut self) -> Option<&mut L> {
        self.observer.as_mut().map(BambuDriver::link_mut)
    }
}

impl<L: Link, H: Launcher> Driver for ConnectDriver<L, H> {
    fn describe(&self) -> Description {
        let mut operations = vec![Operation::Observe, Operation::Stage, Operation::Start];
        if self.observer.is_none() {
            operations.remove(0);
        }
        Description {
            driver_type: "bambu-connect".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            integration: Integration::Controlled,
            operations,
            execution: Execution::Onboard,
            start_confirmation: StartConfirmation::Unconfirmed,
            idempotent_start: false,
        }
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        match self.observer.as_mut() {
            Some(observer) => observer.observe(),
            None => Ok(Observation {
                phase: MachinePhase::Unknown,
                attempt: None,
            }),
        }
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        if !digest::matches(&input.bytes, &input.digest) {
            return Err(DriverError::DigestMismatch);
        }
        let limits = self
            .config
            .fdm_limits
            .ok_or_else(|| DriverError::Refused("MissingLimits".into()))?;
        read_project(&input.bytes, &limits)?;
        self.staged.insert(input.name.clone(), input.bytes.clone());
        Ok(())
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        let attempt = permit.attempt();
        // Bambu Connect may already show it; a person decides there.
        if self.handed.contains(attempt) {
            return StartOutcome::Indeterminate;
        }
        let rejected = |reason: &str| StartOutcome::Rejected {
            reason: reason.to_owned(),
        };
        if let Some(observer) = self.observer.as_mut() {
            match observer.observe() {
                Ok(seen) if seen.attempt.as_ref().is_some_and(|a| &a.id == attempt) => {
                    self.handed.insert(attempt.clone());
                    return StartOutcome::Accepted;
                }
                Ok(seen) if matches!(seen.phase, MachinePhase::Busy | MachinePhase::Paused) => {
                    return rejected("MachineBusy");
                }
                Ok(seen) if seen.phase == MachinePhase::Error => {
                    return rejected("MachineNotReady");
                }
                _ => {}
            }
        }
        let Some(bytes) = self.staged.get(input) else {
            return rejected("InputRejected");
        };
        let name = attempt_name(attempt);
        let file = self.config.inbox.join(format!("{name}.gcode.3mf"));
        let saved =
            std::fs::create_dir_all(&self.config.inbox).and_then(|()| std::fs::write(&file, bytes));
        if saved.is_err() {
            return rejected("InputRejected");
        }
        let url = import_url(&file.to_string_lossy(), &name);
        match self.launcher.open(&url) {
            Ok(()) => {
                self.handed.insert(attempt.clone());
                StartOutcome::Indeterminate
            }
            Err(_) => rejected("BambuConnectMissing"),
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
