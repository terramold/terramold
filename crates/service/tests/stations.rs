//! A configured machine becomes a station the workshop can plan on.

use serde_json::json;
use terramold_driver::Driver;
use terramold_driver_sim::{SimConfig, SimulatedMachine};
use terramold_service::config::{Connection, Dialect, MachineConfig, SiteConfig};
use terramold_service::stations::station;

fn machine(name: &str, dialect: Dialect) -> MachineConfig {
    let mut config: SiteConfig = serde_json::from_value(json!({
        "machines": [{
            "name": name,
            "dialect": dialect,
            "connection": { "serial": { "path": "/dev/ttyUSB0" } }
        }]
    }))
    .unwrap();
    config.machines.remove(0)
}

fn sim() -> Box<dyn Driver> {
    Box::new(SimulatedMachine::new(SimConfig::default()))
}

#[test]
fn a_machine_offers_its_firmware_s_usual_process() {
    let config = SiteConfig::default();
    let grbl = station(&machine("cnc", Dialect::Grbl), &config, sim());
    let marlin = station(&machine("printer", Dialect::Marlin), &config, sim());

    assert_eq!(grbl.candidate.processes, ["cnc"]);
    assert_eq!(marlin.candidate.processes, ["fdm"]);
    assert_eq!(grbl.driver, "grbl");
    assert!(
        !grbl.site.machine().unattended,
        "someone must be there by default"
    );
}

#[test]
fn the_setup_says_what_the_machine_is_and_its_limits() {
    let config: SiteConfig = serde_json::from_value(json!({
        "setup": {
            "laser": {
                "process": "laser",
                "labels": { "terramold.com/model": "twotrees-tts" },
                "settings": { "laserPower": 10 },
                "sizeMm": [300, 300, 50],
                "maxFeedRate": 6000
            },
            "printer": {
                "unattended": true,
                "maxNozzleTemperature": 280,
                "maxBedTemperature": 110
            }
        }
    }))
    .unwrap();
    let laser = station(&machine("laser", Dialect::Grbl), &config, sim());
    let printer = station(&machine("printer", Dialect::Marlin), &config, sim());

    assert_eq!(laser.candidate.processes, ["laser"]);
    assert_eq!(
        laser
            .candidate
            .labels
            .get("terramold.com/model")
            .map(String::as_str),
        Some("twotrees-tts")
    );
    assert_eq!(laser.candidate.settings["laserPower"], json!(10));
    assert_eq!(laser.profile.envelope.max.x, 300.0);
    assert_eq!(laser.profile.max_feed_rate, Some(6000.0));

    assert!(printer.site.machine().unattended);
    let limits = printer.site.machine().fdm_limits.expect("limits are set");
    assert_eq!(limits.max_nozzle_temperature, 280.0);
    assert_eq!(printer.profile.max_nozzle_temperature, Some(280.0));
}

#[test]
fn a_grbl_machine_keeps_its_spindle_limit() {
    let mut cnc = machine("cnc", Dialect::Grbl);
    cnc.max_spindle_speed = Some(1000.0);
    let s = station(&cnc, &SiteConfig::default(), sim());
    assert_eq!(s.profile.max_spindle_speed, Some(1000.0));
    assert!(matches!(cnc.connection, Connection::Serial { .. }));
}

#[test]
fn a_resin_printer_offers_the_specification_s_resin_profile() {
    let config: SiteConfig =
        serde_json::from_value(json!({ "setup": { "halot": { "process": "resin" } } })).unwrap();
    let resin = station(&machine("halot", Dialect::Marlin), &config, sim());
    assert_eq!(resin.candidate.processes, ["terramold.com/resin"]);
}

#[test]
fn an_sdcp_printer_makes_resin_parts() {
    let saturn = station(
        &machine("saturn", Dialect::Sdcp),
        &SiteConfig::default(),
        sim(),
    );
    assert_eq!(saturn.candidate.processes, ["terramold.com/resin"]);
    assert_eq!(saturn.driver, "elegoo-sdcp");
}

#[test]
fn a_halot_printer_makes_resin_parts() {
    let halot = station(
        &machine("halot", Dialect::Halot),
        &SiteConfig::default(),
        sim(),
    );
    assert_eq!(halot.candidate.processes, ["terramold.com/resin"]);
    assert_eq!(halot.driver, "creality-halot");
}
