//! Turns a configured machine into a station the workshop plans on.

use terramold_agent::{AgentConfig, Site};
use terramold_driver::Driver;
use terramold_model::Machine;
use terramold_model::fdm::FdmLimits;
use terramold_prepare::limits::{Envelope, MachineProfile};

use crate::config::{Dialect, MachineConfig, MachineSetup, SiteConfig};
use crate::workshop::Station;

fn usual_process(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Grbl => "cnc",
        Dialect::Marlin
        | Dialect::Bambu
        | Dialect::BambuConnect
        | Dialect::Moonraker
        | Dialect::OctoPrint
        | Dialect::PrusaLink
        | Dialect::Duet
        | Dialect::FlashForge
        | Dialect::Simulated => "fdm",
        Dialect::Sdcp | Dialect::Halot | Dialect::Chitu | Dialect::Anycubic | Dialect::Formlabs => {
            "terramold.com/resin"
        }
    }
}

fn firmware(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Grbl => "grbl",
        Dialect::Marlin => "marlin",
        Dialect::Bambu => "bambu-lan",
        Dialect::Sdcp => "elegoo-sdcp",
        Dialect::Halot => "creality-halot",
        Dialect::BambuConnect => "bambu-connect",
        Dialect::Moonraker => "moonraker",
        Dialect::OctoPrint => "octoprint",
        Dialect::PrusaLink => "prusalink",
        Dialect::Duet => "duet",
        Dialect::FlashForge => "flashforge",
        Dialect::Chitu => "chitu-wifi",
        Dialect::Anycubic => "anycubic-lan",
        Dialect::Formlabs => "formlabs",
        Dialect::Simulated => "simulator",
    }
}

/// The station for `machine`, driven by `driver`, with what `config`
/// says about it. A machine needs someone present unless its setup says it
/// may run unattended.
pub fn station<D: Driver>(machine: &MachineConfig, config: &SiteConfig, driver: D) -> Station<D> {
    let setup = config.setup.get(&machine.name).cloned().unwrap_or_default();
    let process = setup
        .process
        .clone()
        .unwrap_or_else(|| usual_process(machine.dialect).to_owned());
    // Resin is not a profile of the specification yet, so it is qualified.
    let process = if process == "resin" {
        "terramold.com/resin".to_owned()
    } else {
        process
    };

    let mut model = Machine::new(&machine.name);
    model.unattended = setup.unattended;
    if let (Some(nozzle), Some(bed)) = (setup.max_nozzle_temperature, setup.max_bed_temperature) {
        model.fdm_limits = Some(FdmLimits {
            max_nozzle_temperature: nozzle,
            max_bed_temperature: bed,
        });
    }

    let profile = profile(machine, &setup, &process);
    let site = Site::new(model, driver, AgentConfig::default());
    let mut station = Station::new(site, &[&process], firmware(machine.dialect), profile);
    for (key, value) in &setup.labels {
        station.candidate = station.candidate.clone().with_label(key, value);
    }
    for (key, value) in &setup.settings {
        station.candidate = station.candidate.clone().with_setting(key, value.clone());
    }
    station
}

fn profile(machine: &MachineConfig, setup: &MachineSetup, process: &str) -> MachineProfile {
    let envelope = setup
        .size_mm
        .map_or_else(Envelope::default, |[x, y, z]| Envelope::from_size(x, y, z));
    MachineProfile {
        envelope,
        max_feed_rate: setup.max_feed_rate,
        max_spindle_speed: machine.max_spindle_speed,
        laser_max_s: (process == "laser")
            .then_some(machine.max_spindle_speed)
            .flatten(),
        max_nozzle_temperature: setup.max_nozzle_temperature,
        max_bed_temperature: setup.max_bed_temperature,
        ..MachineProfile::default()
    }
}
