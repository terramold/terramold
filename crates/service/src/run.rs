//! Keeps every configured machine in view: opens it, observes it, and
//! opens it again when the link is lost.

use terramold_driver::Driver;
use terramold_driver_serial::{GrblLimits, LinkConfig, SerialDriver};
use terramold_model::MachinePhase;

use crate::config::{Connection, Dialect, MachineConfig};
use crate::console::{MachineSummary, Status};

/// Opens a driver for a configured machine.
pub trait Opener {
    /// Opens `machine`, or says why it cannot.
    fn open(&self, machine: &MachineConfig) -> Result<Box<dyn Driver>, String>;
}

/// Opens machines on serial lines.
#[derive(Debug, Clone, Copy, Default)]
pub struct SerialOpener;

impl Opener for SerialOpener {
    fn open(&self, machine: &MachineConfig) -> Result<Box<dyn Driver>, String> {
        let Connection::Serial { path, baud_rate } = &machine.connection;
        let port = terramold_driver_serial::open(path, *baud_rate).map_err(|e| e.to_string())?;
        let dialect = match machine.dialect {
            Dialect::Grbl => terramold_driver_serial::Dialect::Grbl {
                limits: machine
                    .max_spindle_speed
                    .map(|max_spindle_speed| GrblLimits { max_spindle_speed }),
            },
            Dialect::Marlin => terramold_driver_serial::Dialect::Marlin { fdm_limits: None },
        };
        Ok(Box::new(SerialDriver::new(
            port,
            dialect,
            LinkConfig::default(),
        )))
    }
}

struct Slot {
    config: MachineConfig,
    driver: Option<Box<dyn Driver>>,
    silent: u32,
}

/// Watches the machines of a site.
pub struct Monitor<O> {
    slots: Vec<Slot>,
    opener: O,
    patience: u32,
}

impl<O: Opener> Monitor<O> {
    /// Watches `machines`, opening them with `opener`. A link that stays
    /// silent for more than `patience` ticks is closed and opened again.
    pub fn new(machines: Vec<MachineConfig>, opener: O, patience: u32) -> Self {
        let slots = machines
            .into_iter()
            .map(|config| Slot {
                config,
                driver: None,
                silent: 0,
            })
            .collect();
        Self {
            slots,
            opener,
            patience,
        }
    }

    /// Opens what is closed, observes what is open, and returns the result.
    pub fn tick(&mut self) -> Status {
        let mut machines = Vec::with_capacity(self.slots.len());
        for slot in &mut self.slots {
            let mut message = None;
            if slot.driver.is_none() {
                match self.opener.open(&slot.config) {
                    Ok(driver) => {
                        slot.driver = Some(driver);
                        slot.silent = 0;
                    }
                    Err(reason) => message = Some(format!("Cannot open the machine: {reason}")),
                }
            }
            let observed = slot.driver.as_mut().map(|d| d.observe());
            let (connected, phase) = match observed {
                Some(Ok(observation)) => {
                    slot.silent = 0;
                    (true, observation.phase)
                }
                Some(Err(error)) => {
                    slot.silent += 1;
                    if slot.silent >= self.patience {
                        slot.driver = None;
                    }
                    message = Some(format!("Waiting for the machine to answer: {error}"));
                    (false, MachinePhase::Offline)
                }
                None => (false, MachinePhase::Offline),
            };
            machines.push(MachineSummary {
                name: slot.config.name.clone(),
                firmware: firmware(slot.config.dialect).into(),
                connected,
                phase: format!("{phase:?}"),
                message,
            });
        }
        Status { machines }
    }
}

impl<O> std::fmt::Debug for Monitor<O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Monitor")
            .field("machines", &self.slots.len())
            .field("patience", &self.patience)
            .finish_non_exhaustive()
    }
}

fn firmware(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Grbl => "grbl",
        Dialect::Marlin => "marlin",
    }
}
