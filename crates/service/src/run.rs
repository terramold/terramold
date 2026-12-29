//! Keeps every configured machine in view: opens it, observes it, and
//! opens it again when the link is lost.

use std::thread;
use std::time::{Duration, Instant};

use terramold_driver::Driver;
use terramold_driver_bambu::network::{LanLink, LanSettings};
use terramold_driver_bambu::{BambuConfig, BambuDriver};
use terramold_driver_halot::network::HalotLink;
use terramold_driver_halot::{HalotConfig, HalotDriver};
use terramold_driver_sdcp::network::{SdcpLink, discover};
use terramold_driver_sdcp::{SdcpConfig, SdcpDriver};
use terramold_driver_serial::{GrblLimits, LinkConfig, Port, SerialDriver};
use terramold_model::MachinePhase;
use terramold_model::fdm::FdmLimits;

use crate::config::{Connection, Dialect, MachineConfig, MachineSetup};
use crate::console::{MachineSummary, Status};

/// Opens a driver for a configured machine.
pub trait Opener {
    /// Opens `machine`, or says why it cannot.
    fn open(&self, machine: &MachineConfig) -> Result<Box<dyn Driver>, String>;
}

/// Opens machines on serial lines and on the local network.
#[derive(Debug, Clone, Copy, Default)]
pub struct SerialOpener;

impl Opener for SerialOpener {
    fn open(&self, machine: &MachineConfig) -> Result<Box<dyn Driver>, String> {
        open_machine(machine, None).map(|(driver, _)| driver)
    }
}

/// A GRBL or Marlin driver over a line-based port.
fn line_driver<P: Port>(
    port: P,
    machine: &MachineConfig,
    fdm_limits: Option<FdmLimits>,
) -> Result<Box<dyn Driver>, String> {
    let dialect = match machine.dialect {
        Dialect::Grbl => terramold_driver_serial::Dialect::Grbl {
            limits: machine
                .max_spindle_speed
                .map(|max_spindle_speed| GrblLimits { max_spindle_speed }),
        },
        Dialect::Marlin => terramold_driver_serial::Dialect::Marlin { fdm_limits },
        Dialect::Bambu | Dialect::Sdcp | Dialect::Halot => {
            return Err("this printer is reached over its own network connection".into());
        }
    };
    Ok(Box::new(SerialDriver::new(
        port,
        dialect,
        LinkConfig::default(),
    )))
}

/// How long to wait for a network printer's first answer.
const FIRST_CONTACT: Duration = Duration::from_secs(10);

/// Opens `machine` with the limits its `setup` gives. For a network
/// printer seen for the first time, also returns the fingerprint of its
/// certificate, which the site should keep to pin it.
pub fn open_machine(
    machine: &MachineConfig,
    setup: Option<&MachineSetup>,
) -> Result<(Box<dyn Driver>, Option<String>), String> {
    let fdm_limits = setup.and_then(|s| {
        Some(FdmLimits {
            max_nozzle_temperature: s.max_nozzle_temperature?,
            max_bed_temperature: s.max_bed_temperature?,
        })
    });
    match &machine.connection {
        Connection::Serial { path, baud_rate } => {
            let port =
                terramold_driver_serial::open(path, *baud_rate).map_err(|e| e.to_string())?;
            Ok((line_driver(port, machine, fdm_limits)?, None))
        }
        Connection::Tcp { host, port } => {
            let port = terramold_driver_serial::connect(host, *port).map_err(|e| e.to_string())?;
            Ok((line_driver(port, machine, fdm_limits)?, None))
        }
        Connection::Sdcp { host, extension } => {
            let found = discover(host).map_err(|e| e.to_string())?;
            let link = SdcpLink::connect(&found).map_err(|e| e.to_string())?;
            let config = SdcpConfig {
                extension: extension.clone(),
            };
            Ok((Box::new(SdcpDriver::new(link, config)), None))
        }
        Connection::Halot {
            host,
            password,
            extension,
        } => {
            let link = HalotLink::new(host, password).map_err(|e| e.to_string())?;
            let config = HalotConfig {
                extension: extension.clone(),
            };
            Ok((Box::new(HalotDriver::new(link, config)), None))
        }
        Connection::Adapter { host, port, key } => {
            let transport = terramold_driver_http::HttpTransport::new(
                &format!("http://{host}:{port}"),
                Some(key.clone()),
                Duration::from_secs(10),
            );
            let driver = terramold_driver_adapter::AdapterDriver::connect(transport)
                .map_err(|e| format!("{host}: {e:?}"))?;
            Ok((Box::new(driver), None))
        }
        Connection::BambuLan {
            host,
            serial,
            access_code,
            certificate_sha256,
        } => {
            let link = LanLink::connect(LanSettings {
                host: host.clone(),
                serial: serial.clone(),
                access_code: access_code.clone(),
                certificate_sha256: certificate_sha256.clone(),
            })
            .map_err(|e| e.to_string())?;
            let waited = Instant::now();
            while link.fingerprint().is_none() && waited.elapsed() < FIRST_CONTACT {
                thread::sleep(Duration::from_millis(200));
            }
            let pin = match (certificate_sha256, link.fingerprint()) {
                (None, Some(seen)) => Some(seen),
                (None, None) => return Err(format!("{host} did not answer")),
                _ => None,
            };
            let config = BambuConfig {
                fdm_limits,
                use_ams: setup.is_some_and(|s| s.use_ams),
            };
            Ok((Box::new(BambuDriver::new(link, config)), pin))
        }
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
        Status {
            machines,
            ..Status::default()
        }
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
        Dialect::Bambu => "bambu",
        Dialect::Sdcp => "sdcp",
        Dialect::Halot => "halot",
    }
}
